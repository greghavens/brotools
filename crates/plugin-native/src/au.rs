//! Audio Units of version 2, in safe code on top of `auc`. They are made, started, asked
//! and ended on the main thread, by way of `Word::Call`. Their audio runs on the thread
//! that speaks with Bro Tools, which waits for the main one wherever both may not go on at
//! once.
use super::{
    auc::{self, ASYNC, About, CONTROLS, Code, FIGURES, INPUT, Instance, OUTPUT},
    host::{ENDED, Maker, Word, key_name},
    vst3::there,
};
use brotools_hosting::presets::State;
use brotools_hosting::{
    Frame, Result, Unit,
    clap::{AU, Found, LONG, parts_of},
    helper::{News, Opening},
    table::{Stamp, Table},
    wire::{BLOCK, KNOBS, Kind, Knob, LATEST, MOVES, Places, STATE, Saved, accepted},
};
use rtrb::Consumer;
use std::{
    collections::BTreeSet,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering::Release},
        mpsc::{Receiver, Sender, TryRecvError, sync_channel},
    },
};

/// Those of the system itself. Its bundle does not name all that is in it.
const SYSTEM: &str = "/System/Library/Components/CoreAudio.component";
const APPLE: [u8; 4] = *b"appl";
const EFFECT: [u8; 4] = *b"aufx";
/// An effect that can also hear notes.
const MUSIC: [u8; 4] = *b"aumf";
const INSTRUMENT: [u8; 4] = *b"aumu";
/// Ahead of a state, which is a property list.
use brotools_hosting::presets::{AU as HEAD, AU_OWN, Preset};
/// So many blocks that fail one after the other are the end of it.
const FAILS: u32 = 64;

/// The three codes with a line between them, as `auval` and others write them. None for one
/// that cannot be written so.
fn id(code: Code) -> Option<String> {
    let code = code.map(u32::to_be_bytes);
    let plain = |c: &u8| c.is_ascii_graphic() || *c == b' ';
    if !code.iter().flatten().all(plain) {
        return None;
    }
    let [a, b, c] = code.map(|c| String::from_utf8_lossy(&c).into_owned());
    Some(format!("{a}-{b}-{c}"))
}
/// A line can also be a part of a code, so what counts is the place.
fn code(id: &str) -> Option<Code> {
    let all: &[u8; 14] = id.as_bytes().try_into().ok()?;
    let four = |n: usize| Some(u32::from_be_bytes(*all[n..].first_chunk()?));
    let own = [four(0)?, four(5)?, four(10)?];
    (all[4] == b'-' && all[9] == b'-').then_some(own)
}
/// What a bundle has. Runs none of its code, as the system knows all this.
pub(super) fn list(bundle: &Path) -> Result<Vec<Found>> {
    let place = bundle.canonicalize()?;
    let all = match place {
        _ if place == Path::new(SYSTEM) => auc::all([0, 0, u32::from_be_bytes(APPLE)]),
        // The others there have parts of these once more.
        _ if place.starts_with("/System") => vec![],
        _ => {
            let missing = |code| About {
                code,
                name: String::new(),
                version: 0,
                flags: 0,
            };
            let all = auc::named(&place)?.into_iter();
            all.map(|c| auc::all(c).into_iter().next().unwrap_or_else(|| missing(c)))
                .collect()
        }
    };
    let text = |s: &str| -> String {
        let plain = s.trim().chars();
        let plain = plain.map(|c| if c.is_control() { ' ' } else { c });
        plain.take(LONG).collect()
    };
    let mut seen = BTreeSet::new();
    let found = |one: About| {
        let kind = one.code[0].to_be_bytes();
        let id = id(one.code).filter(|_| [EFFECT, MUSIC, INSTRUMENT].contains(&kind))?;
        let (vendor, name) = one.name.split_once(':').unwrap_or(("", &one.name));
        let not = match one.flags & ASYNC {
            _ if one.name.is_empty() => Some("The system does not know it yet"),
            0 => None,
            _ => Some("It needs a newer way to be opened"),
        };
        let [a, b, c, d] = one.version.to_be_bytes();
        seen.insert(id.clone()).then(|| Found {
            id,
            name: text(name),
            vendor: text(vendor),
            version: format!("{}.{c}.{d}", u16::from_be_bytes([a, b])),
            instrument: kind == INSTRUMENT,
            not: not.map(Into::into),
        })
    };
    Ok(all.into_iter().filter_map(found).collect())
}

/// What a unit brings along. Runs its code.
pub(super) fn presets(id: &str) -> Result<Vec<Preset>> {
    let mut unit = Instance::make(code(id).ok_or("this names no Audio Unit")?)?;
    let all = unit.presets().into_iter().map(|(number, name)| Preset {
        name: name
            .chars()
            .filter(|c| !c.is_control())
            .take(LONG)
            .collect(),
        values: Default::default(),
        state: Some(State([&AU_OWN[..], &number.to_le_bytes()].concat().into())),
    });
    let all = all.collect();
    unit.end();
    Ok(all)
}
/// Seconds as frames. Forever is the most that there is, and nonsense is nothing.
fn frames(seconds: f64, rate: u32) -> u32 {
    (seconds * f64::from(rate)).round() as u32
}
/// A unit that was made. Each step is taken back once, and only if it was taken, on the
/// main thread.
struct Core {
    unit: Instance,
    rate: u32,
    /// Its key input has a source.
    keyed: bool,
    begun: Mutex<bool>,
}
impl Core {
    fn begun(&self) -> MutexGuard<'_, bool> {
        self.begun.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn load(&self, state: &[u8]) -> Result<()> {
        if let Some(own) = state.strip_prefix(AU_OWN).and_then(|o| o.try_into().ok()) {
            return self.unit.choose(i32::from_le_bytes(own));
        }
        let own = state.strip_prefix(HEAD);
        self.unit
            .load(own.ok_or("its state is not one of an Audio Unit")?)
    }
    fn save(&self) -> Saved {
        match self.unit.save() {
            Ok(None) => Saved::Nothing,
            Ok(Some(own)) if own.len() + HEAD.len() <= STATE => {
                Saved::State([&HEAD[..], &own].concat().into())
            }
            Ok(Some(_)) => Saved::Failed("its state is too large".into()),
            Err(e) => Saved::Failed(e.to_string()),
        }
    }
    /// Starts it, and returns its channels in and out: two each, if it can.
    fn start(&self) -> Result<[u32; 2]> {
        for (scope, way) in [(INPUT, "input"), (OUTPUT, "output")] {
            if self.unit.elements(scope) == 0 {
                return Err(format!("it has no audio {way}").into());
            }
        }
        let mut why = None;
        let keyed = self.keyed && self.unit.elements(INPUT) > 1;
        let keys = if keyed { &[2, 1][..] } else { &[0] };
        let all = [[2, 2], [1, 2], [1, 1], [2, 1]].into_iter();
        for (channels, key) in all.flat_map(|c| keys.iter().map(move |k| (c, *k))) {
            match self.unit.begin(self.rate, channels, key) {
                Ok(()) => {
                    *self.begun() = true;
                    if self.unit.plays(self.rate, channels, keyed) {
                        return Ok(channels);
                    }
                    // Only a unit that has stopped can be told of other channels.
                    self.stop()?;
                    let other = "it plays in another format than it was told";
                    why = why.or(Some(other.into()));
                }
                Err(e) => why = why.or(Some(e)),
            }
        }
        Err(why.unwrap_or_else(|| "it does not start".into()))
    }
    fn stop(&self) -> Result<()> {
        let mut begun = self.begun();
        if *begun {
            self.unit.stop()?;
            *begun = false;
        }
        Ok(())
    }
    /// Its delay and how long it rings on.
    fn figures(&self) -> Result<[u32; 2]> {
        let [late, tail] = self.unit.figures();
        let own = frames(late, self.rate);
        match late.is_finite() && late >= 0. && own <= LATEST {
            true => Ok([own, frames(tail, self.rate)]),
            false => Err(format!("a delay of {late} seconds makes no sense").into()),
        }
    }
    /// Its controls, and how many are left out.
    fn knobs(&self) -> (Vec<Knob>, u32) {
        let (all, count) = self.unit.controls();
        let mut seen = BTreeSet::new();
        let all = all.into_iter().map(knob);
        let all = all.filter(|k| k.is_sound() && seen.insert(k.id));
        let all = all.take(KNOBS).collect::<Vec<_>>();
        let omitted = count.saturating_sub(all.len() as u32);
        (all, omitted)
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        // It ends in any case.
        if let Err(e) = self.stop() {
            eprintln!("brotools-plugin-helper: {e}");
        }
        self.unit.end();
    }
}
fn knob(own: auc::Control) -> Knob {
    let mut knob = Knob {
        id: own.id,
        name: own.name.chars().filter(|c| !c.is_control()).collect(),
        group: String::new(),
        least: own.least.into(),
        most: own.most.into(),
        start: own.start.into(),
        now: own.now.into(),
        kind: Kind {
            steps: own.steps,
            automated: true,
            hidden: own.hidden,
            shows: own.shows,
        },
        words: Default::default(),
    };
    let (least, most) = match own.steps {
        true => (knob.least.ceil(), knob.most.floor()),
        false => (knob.least, knob.most),
    };
    // Where it stands can lie a little beside what it can be.
    if least <= most {
        knob.start = knob.fits(if knob.start.is_finite() {
            knob.start
        } else {
            least
        });
        knob.now = knob.fits(knob.now);
    }
    knob
}

/// The controls, and how many are left out.
type Controls = (Vec<Knob>, u32);
/// The audio of one unit.
struct Audio {
    /// None only once it ends, which it does on the main thread.
    core: Option<Arc<Core>>,
    main: Sender<Word>,
    channels: [u32; 2],
    /// What the key input is called, and what it gets with the next block.
    key: Option<String>,
    side: Option<[Frame; BLOCK]>,
    latency: u32,
    tail: u32,
    table: Arc<Table>,
    /// Later ones, made by the main thread.
    tables: Consumer<Arc<Table>>,
    /// The last edit of a control, and the last that the unit has.
    edit: u64,
    had: Arc<AtomicU64>,
    /// Controls that move later in the next block, by their numbers: where and to what.
    moves: Vec<(u32, usize, f64)>,
    fails: u32,
    places: Places,
    /// The frame that follows the last block.
    next: Option<i64>,
    /// Why it cannot go on.
    broken: Option<String>,
    news: Vec<News>,
    saved: Option<Receiver<Saved>>,
    /// What comes of a state that it takes back, with its controls by then.
    laying: Option<Receiver<Result<Controls>>>,
}
/// Opens one, for the thread of the audio.
pub(super) fn open(how: &Opening, main: Sender<Word>) -> Result<Box<dyn Unit>> {
    let (id, _) = parts_of(AU, how.name).ok_or("this names no plug-in")?;
    let code = code(id).ok_or("this names no Audio Unit")?;
    let (rate, state) = (how.rate, how.state.map(Vec::from));
    let keyed = how.keyed;
    let values = how.values.to_vec();
    let made = there(&main, move || -> Result<_> {
        let core = Core {
            unit: Instance::make(code)?,
            rate,
            keyed,
            begun: Mutex::new(false),
        };
        if let Some(state) = &state {
            core.load(state)?;
        }
        // Ahead of the start, as its delay can depend on them. They keep to the same rule
        // as those that a hand moves.
        for (id, value) in accepted(&core.knobs().0, &values) {
            core.unit.set(id, value as f32, 0)?;
        }
        let channels = core.start()?;
        // All that it has told of until now is in what follows.
        core.unit.heard(u32::MAX);
        let (figures, knobs) = (core.figures()?, core.knobs());
        let key = core.unit.key().map(|k| key_name(k.as_bytes()));
        Ok((Arc::new(core), (channels, key), figures, knobs))
    })?;
    let (core, (channels, key), [latency, tail], (knobs, omitted)) = made?;
    let had = Arc::<AtomicU64>::default();
    let (mut maker, tables) = Maker::new(had.clone());
    let stamp = maker.stamp();
    let table = maker.keep(Table::new(knobs, omitted, stamp));
    let own = Arc::downgrade(&core);
    // Whenever its controls are others or stand elsewhere, the main thread reads them.
    let look = Box::new(move || {
        let Some(core) = own.upgrade() else {
            return false;
        };
        let (changed, stamp) = (core.unit.heard(CONTROLS) != 0, maker.stamp());
        if changed
            && !maker.give(|| {
                let (knobs, omitted) = core.knobs();
                Table::new(knobs, omitted, stamp)
            })
        {
            core.unit.tell(CONTROLS);
        }
        maker.sweep(|_| true);
        true
    });
    main.send(Word::Watch(look)).map_err(|_| ENDED)?;
    Ok(Box::new(Audio {
        core: Some(core),
        main,
        channels,
        key,
        side: None,
        latency,
        tail,
        table,
        tables,
        edit: 0,
        had,
        // Those that are set again come at the start of a block.
        moves: Vec::with_capacity(KNOBS + MOVES),
        fails: 0,
        places: Places::default(),
        next: None,
        broken: None,
        news: Vec::with_capacity(KNOBS),
        saved: None,
        laying: None,
    }))
}
impl Audio {
    fn core(&self) -> Arc<Core> {
        self.core.clone().expect("it has not ended")
    }
    /// It has another delay by now, or rings on for longer.
    fn measure(&mut self) -> Result<()> {
        let core = self.core();
        let [latency, tail] = there(&self.main, move || core.figures())??;
        self.latency = latency;
        if tail != self.tail {
            self.tail = tail;
            self.news.push(News::Tail(tail));
        }
        Ok(())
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
        self.table.all()
    }
    fn omitted(&self) -> u32 {
        self.table.omitted
    }
    fn set(&mut self, id: u32, value: f64) {
        if let Some((place, value)) = self.table.accepts(id, value) {
            match self.core().unit.set(id, value as f32, 0) {
                Ok(()) => {
                    self.edit += 1;
                    self.table.stand(place, value, self.edit);
                }
                Err(e) => eprintln!("brotools-plugin-helper: {e}"),
            }
        }
    }
    fn ride(&mut self, place: usize, at: usize, value: f64) {
        // It counts from the piece of the block that it falls into.
        if let Some(knob) = self.table.get(place)
            && self.moves.len() < self.moves.capacity()
        {
            self.moves.push((knob.id, at, value));
        }
    }
    fn key(&self) -> Option<String> {
        self.key.clone()
    }
    fn hear(&mut self, key: Option<&[Frame; BLOCK]>) {
        self.side = key.copied();
    }
    fn place(&mut self, places: &Places) {
        self.places = *places;
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        if let Some(why) = self.broken.take() {
            return Err(why.into());
        }
        let core = self.core();
        if core.unit.heard(FIGURES) != 0 {
            self.measure()?;
        }
        let side = self.side.take();
        let mut done = Ok(());
        // It can only be told of one place at a time.
        for (part, spot) in self.places.pieces() {
            let frame = spot.map(|s| s.frame);
            for &(id, at, value) in self.moves.iter().filter(|m| part.contains(&m.1)) {
                if let Some(place) = self.table.place(id) {
                    let at = (at - part.start) as u32;
                    if core.unit.set(id, value as f32, at).is_ok() {
                        self.edit += 1;
                        self.table.stand(place, value, self.edit);
                    }
                }
            }
            core.unit
                .place(spot.as_ref(), core.rate, self.next == frame);
            // It stays where it is while nothing plays.
            self.next = spot.map(|s| s.frame + if s.plays { part.len() as i64 } else { 0 });
            done = done.and(core.unit.render(
                &mut audio[part.clone()],
                side.as_ref().map(|s| &s[part]),
                self.channels,
            ));
        }
        self.moves.clear();
        self.had.store(self.edit, Release);
        if let Err(e) = done {
            self.fails += 1;
            if self.fails >= FAILS {
                return Err(format!("it fails all the time: {e}").into());
            }
            eprintln!("brotools-plugin-helper: {e}");
            // Bro Tools plays the dry signal in place of what is no number.
            audio.fill([f32::NAN; 2]);
            return Ok(());
        }
        self.fails = 0;
        Ok(())
    }
    fn reset(&mut self) {
        self.next = None;
        let core = self.core();
        let done = there(&self.main, move || core.unit.reset());
        // The next block tells.
        self.broken = done.and_then(|d| d).err().map(|e| e.to_string());
    }
    fn save(&mut self) {
        let (answer, answered) = sync_channel(1);
        let core = self.core();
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
    fn lay(&mut self, state: Arc<[u8]>) {
        self.moves.clear();
        let (answer, answered) = sync_channel(1);
        let core = self.core();
        // Audio Units take that from the main thread while they play.
        let call = move || _ = answer.send(core.load(&state).map(|()| core.knobs()));
        // If it has ended, `laid` tells.
        let _ = self.main.send(Word::Call(Box::new(call)));
        self.laying = Some(answered);
    }
    fn laid(&mut self) -> Option<Result<()>> {
        let knobs = match self.laying.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(ENDED.into()),
            Ok(knobs) => knobs,
        };
        self.laying = None;
        Some(knobs.map(|(knobs, omitted)| {
            let stamp = Stamp {
                number: self.table.stamp.number,
                seen: self.edit,
            };
            self.table = Arc::new(Table::new(knobs, omitted, stamp));
            self.news.push(News::Knobs(self.table.clone()));
        }))
    }
    fn news(&mut self, to: &mut Vec<News>) {
        while let Ok(table) = self.tables.pop() {
            let old = std::mem::replace(&mut self.table, table);
            self.table.follow(&old, &mut self.news);
            self.news.push(News::State);
        }
        to.append(&mut self.news);
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        // It ends on the main thread, behind all that was sent before. If that thread is
        // gone there is no place where it could.
        let core = self.core.take();
        if let Err(e) = self.main.send(Word::Call(Box::new(move || drop(core)))) {
            std::mem::forget(e);
        }
    }
}
