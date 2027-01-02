//! LV2 plug-ins, in safe code on top of `lv2c`. They are made, started, asked and ended on
//! the main thread, by way of `Word::Call`. Their audio runs on the thread that speaks
//! with Bro Tools, which waits for the main one wherever both may not go on at once.
use super::{
    host::{ENDED, Word, key_name},
    lv2c::{Instance, Memory, Property, WAITS, check, find},
    lv2u::{NONE, Values, Window},
    pane::{Line, Opened, Said, Size, TAKES, View},
    vst3::there,
};
use brotools_hosting::{
    Frame, Result, Unit,
    clap::{Found, LONG, LV2, parts_of},
    helper::{News, Opening},
    lv2::{self, Kind, Plugin},
    notes::{ROOM, Strike},
    wire::{self, BLOCK, HandMove, KNOBS, Knob, LATEST, Pane, Places, STATE, Saved, Show, Spot},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering::Relaxed},
        mpsc::{Receiver, Sender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

/// Ahead of a state, with its version. Then come the length of the rest and its number,
/// how many controls and values there are, and these.
const HEAD: &[u8; 4] = b"LV2\x01";
/// Version two adds a storage tag before each property's data. A referenced
/// asset replaces its absolute path on disk only. The plug-in sees normal POD.
const REFERENCES: &[u8; 4] = b"LV2\x02";
const PATH: &str = "http://lv2plug.in/ns/ext/atom#Path";
/// Property key -> (path passed to the plug-in, verified bundle reference).
type Assets = BTreeMap<String, (Vec<u8>, Vec<u8>)>;
/// How long one is heard that rings on without telling for how long.
const RINGS: u32 = 10;
/// A hand that does not move for so long has let go, if nobody tells.
const RESTS: Duration = Duration::from_millis(300);

/// What a bundle has. Runs the code of those that can be played.
pub(super) fn list(bundle: &Path) -> Result<Vec<Found>> {
    let all = lv2::read(bundle)?.into_iter();
    // One that cannot be named later is left out.
    let all = all.filter(|p| p.uri.len() <= LONG && !p.uri.contains(char::is_control));
    let all = all.map(|p| {
        let opens = || find(&p.library, &p.uri).err().map(|e| e.to_string());
        let not = p.not.or_else(opens);
        Found {
            id: p.uri,
            name: p.name,
            vendor: p.vendor,
            version: p.version,
            instrument: p.instrument,
            not: not.map(|n| n.chars().take(2 * LONG).collect()),
        }
    });
    Ok(all.collect())
}

pub(super) fn presets(folder: &Path, uri: &str) -> Result<Vec<brotools_hosting::presets::Preset>> {
    let mut budget = lv2::AssetBudget::default();
    lv2::presets_with_references(folder, uri, |slot, properties, required| {
        properties.iter().try_for_each(check).ok()?;
        let mut assets = Assets::new();
        for (key, kind, _, value) in &properties {
            if kind != PATH {
                continue;
            }
            match budget
                .capture_declared(folder, uri, key, value, Some(slot))
                .ok()?
            {
                Some(reference) => {
                    assets.insert(key.clone(), (value.clone(), reference));
                }
                None if required => return None,
                None => {}
            }
        }
        if required && assets.is_empty() {
            return None;
        }
        let bytes = write(&(vec![], properties), &assets);
        Some(brotools_hosting::presets::State(bytes.into()))
    })
}
fn put(to: &mut Vec<u8>, part: &[u8]) {
    to.extend((part.len() as u32).to_le_bytes());
    to.extend(part);
}
fn take<'a>(from: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (long, rest) = from.split_first_chunk::<4>()?;
    let (own, rest) = rest.split_at_checked(u32::from_le_bytes(*long) as usize)?;
    *from = rest;
    Some(own)
}
/// The controls by their symbols, and what the plug-in has said.
type State = (Vec<(String, f32)>, Vec<Property>);
fn write((controls, own): &State, assets: &Assets) -> Vec<u8> {
    // Only keep a reference while that exact path is returned for that key.
    // A plug-in can drop the property or choose a different file at any time.
    let reference = |(key, kind, _, data): &Property| {
        let (absolute, saved) = assets.get(key)?;
        (kind == PATH && data == absolute).then_some(saved)
    };
    let tagged = own.iter().any(|p| reference(p).is_some());
    let header = if tagged { REFERENCES } else { HEAD };
    let counts = [controls.len(), own.len()].map(|n| (n as u32).to_le_bytes());
    let mut all = counts.concat();
    for (symbol, value) in controls {
        put(&mut all, symbol.as_bytes());
        put(&mut all, &value.to_le_bytes());
    }
    for property @ (key, kind, flags, bytes) in own {
        put(&mut all, key.as_bytes());
        put(&mut all, kind.as_bytes());
        put(&mut all, &flags.to_le_bytes());
        let saved = reference(property);
        if tagged {
            all.extend(u32::from(saved.is_some()).to_le_bytes());
        }
        put(&mut all, saved.unwrap_or(bytes));
    }
    let long = (all.len() as u32).to_le_bytes();
    let mark = lv2::number(&all).to_le_bytes();
    [&header[..], &long, &mark, &all].concat()
}
/// None unless all of it is there and makes sense.
fn read(all: &[u8]) -> Option<(State, BTreeSet<String>)> {
    let next = |all: &mut &[u8]| {
        let (own, rest) = all.split_first_chunk::<4>()?;
        *all = rest;
        Some(u32::from_le_bytes(*own))
    };
    let tagged = all.starts_with(REFERENCES);
    let mut all = all.strip_prefix(if tagged { REFERENCES } else { HEAD })?;
    let mut references = BTreeSet::new();
    let (long, mark) = (next(&mut all)?, next(&mut all)?);
    if (long as usize, mark) != (all.len(), lv2::number(all)) {
        return None;
    }
    let (controls, own) = (next(&mut all)?, next(&mut all)?);
    let text = |all: &mut &[u8]| String::from_utf8(take(all)?.into()).ok();
    let four = |all: &mut &[u8]| take(all)?.try_into().ok();
    let mut state = State::default();
    let mut seen = BTreeSet::new();
    for _ in 0..controls {
        let one = (text(&mut all)?, f32::from_le_bytes(four(&mut all)?));
        if !one.1.is_finite() || !seen.insert(one.0.clone()) {
            return None;
        }
        state.0.push(one);
    }
    seen.clear();
    for _ in 0..own {
        let names = (text(&mut all)?, text(&mut all)?);
        let flags = u32::from_le_bytes(four(&mut all)?);
        if tagged {
            match next(&mut all)? {
                0 => {}
                1 if names.1 == PATH => {
                    references.insert(names.0.clone());
                }
                _ => return None,
            }
        }
        let one = (names.0, names.1, flags, take(&mut all)?.into());
        if check(&one).is_err() || !seen.insert(one.0.clone()) {
            return None;
        }
        state.1.push(one);
    }
    (all.is_empty() && tagged != references.is_empty()).then_some((state, references))
}

fn restore_state(folder: &Path, uri: &str, bytes: &[u8]) -> Result<(State, Assets)> {
    let (mut state, references) = read(bytes).ok_or("its state is damaged or not one of LV2")?;
    let mut assets = Assets::new();
    let mut budget = lv2::AssetBudget::default();
    let mut remaining = STATE
        .checked_sub(bytes.len())
        .ok_or("its state is too large")?;
    for (key, _, _, data) in &mut state.1 {
        if references.contains(key) {
            let absolute = budget.resolve_preset(folder, uri, key, data)?;
            remaining = (remaining + data.len())
                .checked_sub(absolute.len())
                .ok_or("LV2 asset paths exceed the state limit")?;
            let saved = std::mem::replace(data, absolute);
            assets.insert(key.clone(), (data.clone(), saved));
        }
    }
    Ok((state, assets))
}

/// Only properties restored from a verified reference can grant a new
/// reference. The plug-in still sees the original absolute POD values.
struct Installed {
    folder: PathBuf,
    uri: String,
    known: Assets,
}
impl Installed {
    fn replacements(&self, state: &State) -> Option<Assets> {
        let linked = state.1.iter().filter_map(|(key, kind, flags, data)| {
            let (old, saved) = self.known.get(key)?;
            (kind == PATH).then_some((key, *flags, data, old, saved))
        });
        // Unknown, portable and abstract values stay opaque. Avoid any
        // filesystem work at all when only ordinary controls changed.
        let mut changed = linked
            .clone()
            .filter(|(_, flags, data, old, _)| *flags == 1 && data != old)
            .peekable();
        changed.peek()?;
        let root = self.folder.canonicalize().ok()?;
        let local = |value: &[u8]| {
            let Some(name) = std::ffi::CStr::from_bytes_with_nul(value)
                .ok()
                .and_then(|v| v.to_str().ok())
            else {
                return false;
            };
            let path = Path::new(name);
            let Ok(tail) = path.strip_prefix(&root) else {
                return false;
            };
            // No sibling, traversal, or spelling that would change when
            // reconstructed from its relative name after moving the bundle.
            tail.components()
                .all(|p| matches!(p, std::path::Component::Normal(_)))
                && root
                    .join(tail.components().collect::<PathBuf>())
                    .as_os_str()
                    == path.as_os_str()
        };
        let mut changed = changed
            .filter(|(_, _, data, old, _)| local(old) && local(data))
            .peekable();
        changed.peek()?;
        // Reserve the unchanged entries first, including any sibling
        // documents. The combined state must fit one restore budget.
        let mut budget = lv2::AssetBudget::default();
        let mut next = Assets::new();
        for (key, _, data, old, saved) in linked {
            if data == old {
                if budget
                    .resolve_preset(&self.folder, &self.uri, key, saved)
                    .ok()?
                    .as_slice()
                    != old.as_slice()
                {
                    return None;
                }
                next.insert(key.clone(), (old.clone(), saved.clone()));
            }
        }
        let kept = next.len();
        for (key, _, data, _, _) in changed {
            if let Ok(Some(reference)) = budget.capture(&self.folder, data) {
                next.insert(key.clone(), (data.clone(), reference));
            }
        }
        (next.len() > kept).then_some(next)
    }
    fn snapshot(self: &Arc<Self>, state: &State) -> (Vec<u8>, Arc<Self>) {
        if let Some(known) = self.replacements(state) {
            let bytes = write(state, &known);
            if bytes.len() <= STATE {
                return (
                    bytes,
                    Arc::new(Self {
                        folder: self.folder.clone(),
                        uri: self.uri.clone(),
                        known,
                    }),
                );
            }
        }
        (write(state, &self.known), self.clone())
    }
}

/// A plug-in that was made. Each step is taken back once, and only if it was taken, on
/// the main thread.
struct Core {
    instance: Instance,
    active: Mutex<bool>,
}
impl Core {
    fn active(&self) -> MutexGuard<'_, bool> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// From the beginning, whatever it did before.
    fn start(&self) {
        self.stop();
        self.instance.activate();
        *self.active() = true;
    }
    fn stop(&self) {
        if std::mem::take(&mut *self.active()) {
            self.instance.deactivate();
        }
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.instance.retire();
        self.stop();
        self.instance.end();
    }
}

/// The audio of one plug-in.
struct Audio {
    /// None only once it ends, which it does on the main thread.
    core: Option<Arc<Core>>,
    main: Sender<Word>,
    plugin: Plugin,
    /// What each port leads to.
    ports: Vec<Memory>,
    /// The ports for the track, in and out.
    ways: [Vec<usize>; 2],
    /// Those of the key input, and what that gets with the next block.
    key: Vec<usize>,
    side: Option<[Frame; BLOCK]>,
    latency: u32,
    tail: u32,
    knobs: Vec<Knob>,
    /// The port of each of them.
    lines: Vec<Option<usize>>,
    omitted: u32,
    saved: Option<Receiver<(Saved, Arc<Installed>)>>,
    rate: f32,
    places: Places,
    /// The notes of the next block.
    notes: Vec<Strike>,
    /// What it was told last, and the sample from which that would count on.
    told: Option<(i64, Spot)>,
    /// It says its state once so much of its work is done, and does not wait longer.
    waits: Option<(u64, Instant)>,
    /// Why it cannot go on.
    broken: Option<String>,
    /// What its window has to know of the ports, and where the bundle is.
    values: Values,
    installed: Arc<Installed>,
    /// The control of each port, if that is one.
    heads: Vec<Option<usize>>,
    /// The ports that a hand is on. Many windows do not tell when it lets go, and then
    /// this is when it moved them last.
    held: Vec<(u32, Option<Instant>)>,
    news: Vec<News>,
    line: Line,
}
/// The controls that a hand can move, and how many make no sense.
fn knobs(plugin: &Plugin, rate: u32) -> (Vec<Knob>, u32) {
    let all = plugin.ports.iter();
    let own = all.filter(|p| p.kind == Kind::Control && p.input);
    let count = own.clone().count();
    let own = own.map(|port| {
        let rate = if port.rated { f64::from(rate) } else { 1. };
        let mut knob = Knob {
            id: port.id,
            name: port.name.clone(),
            group: String::new(),
            least: port.least * rate,
            most: port.most * rate,
            start: port.start * rate,
            now: 0.,
            kind: wire::Kind {
                steps: port.steps,
                automated: true,
                hidden: port.hidden,
                shows: false,
            },
            words: port.words.clone(),
        };
        knob.words.names.iter_mut().for_each(|n| n.0 *= rate);
        let there = knob.least..=knob.most;
        knob.words.names.retain(|n| there.contains(&n.0));
        if knob.least <= knob.most {
            knob.start = knob.start.clamp(knob.least, knob.most);
            knob.now = knob.start;
        }
        knob
    });
    let own = own.filter(Knob::is_sound).take(KNOBS).collect::<Vec<_>>();
    let omitted = count - own.len();
    (own, omitted as u32)
}
fn port(plugin: &Plugin, id: u32) -> Option<usize> {
    let mut all = plugin.ports.iter();
    all.position(|p| p.id == id && p.input && p.kind == Kind::Control)
}
/// Opens one, for the thread of the audio.
pub(super) fn open(how: &Opening, main: Sender<Word>) -> Result<Box<dyn Unit>> {
    let (id, file) = parts_of(LV2, how.name).ok_or("this names no plug-in")?;
    let (id, file) = (id.to_owned(), file.to_owned());
    let folder = PathBuf::from(&file);
    let (state, assets) = match how.state {
        None => (State::default(), Assets::new()),
        Some(state) => restore_state(&folder, &id, state)?,
    };
    let (rate, offline, (controls, own)) = (how.rate, how.offline, state);
    let made = there(&main, move || -> Result<_> {
        let bundle = Path::new(&file);
        let all = lv2::read(bundle)?;
        let plugin = all.into_iter().find(|p| p.uri == id);
        let plugin = plugin.ok_or("the bundle has no such plug-in")?;
        if let Some(why) = plugin.not {
            return Err(why.into());
        }
        let found = find(&plugin.library, &id)?;
        let core = Core {
            instance: Instance::make(found, (rate, BLOCK), bundle, offline)?,
            active: Mutex::new(false),
        };
        if !own.is_empty() {
            core.instance.restore(&own)?;
        }
        core.instance.employ()?;
        Ok((Arc::new(core), plugin))
    })?;
    let (core, plugin) = made?;
    let (all, omitted) = knobs(&plugin, rate);
    let memory = |port: &lv2::Port| match port.kind {
        Kind::Audio | Kind::Voltage => Memory::new(BLOCK * 4),
        Kind::Control => Memory::new(8),
        // With room for all notes of a block and its places.
        Kind::Events(room) if port.notes && room > 0 => {
            Memory::events(room.max(ROOM * 24 + (1 << 16)), true)
        }
        Kind::Events(room) => Memory::events(room, port.input),
    };
    let line = Line::new(&main);
    let heads = plugin.ports.iter().map(|p| {
        let own = p.input && p.kind == Kind::Control;
        all.iter().position(|k| own && k.id == p.id)
    });
    let heads = heads.collect();
    let values = plugin.ports.iter().map(|_| AtomicU32::new(NONE)).collect();
    let installed = Arc::new(Installed {
        folder,
        uri: plugin.uri.clone(),
        known: assets,
    });
    let mut unit = Audio {
        core: Some(core),
        main,
        ports: plugin.ports.iter().map(memory).collect(),
        ways: [plugin.main(true), plugin.main(false)],
        key: plugin.key().map(|k| k.0).unwrap_or_default(),
        side: None,
        latency: 0,
        tail: if plugin.rings { rate * RINGS } else { 0 },
        lines: all.iter().map(|k| port(&plugin, k.id)).collect(),
        plugin,
        knobs: all,
        omitted,
        saved: None,
        rate: rate as f32,
        places: Places::default(),
        notes: Vec::with_capacity(ROOM),
        told: None,
        waits: None,
        broken: None,
        values,
        installed,
        held: Vec::with_capacity(KNOBS),
        news: Vec::with_capacity(KNOBS),
        line,
        heads,
    };
    unit.begin(&controls, how.values)?;
    Ok(Box::new(unit))
}
impl Audio {
    /// Where a control is by now.
    fn port(&self, id: u32) -> Option<usize> {
        port(&self.plugin, id)
    }
    fn core(&self) -> Arc<Core> {
        self.core.clone().expect("it has not ended")
    }
    fn begin(&mut self, controls: &[(String, f32)], values: &[(u32, f64)]) -> Result<()> {
        // Those that no hand can move stand where they start too.
        for (port, memory) in self.plugin.ports.iter().zip(&mut self.ports) {
            if port.kind == Kind::Control {
                memory.floats()[0] = port.start as f32;
            }
        }
        let own = self.knobs.iter().map(|k| (k.id, k.now)).collect::<Vec<_>>();
        let kept = controls.iter().filter_map(|(symbol, value)| {
            let port = self.plugin.ports.iter().find(|p| p.symbol == *symbol);
            Some((port?.id, f64::from(*value)))
        });
        let kept = kept.collect::<Vec<_>>();
        for &(id, value) in own.iter().chain(&kept).chain(values) {
            self.set(id, value);
        }
        let core = self.core();
        for (n, (port, memory)) in self.plugin.ports.iter().zip(&mut self.ports).enumerate() {
            let there = port.kind != Kind::Events(0);
            core.instance.connect(n as u32, there.then_some(memory));
        }
        self.start()?;
        // It says how late it is once it has run, which it always does for a whole block.
        if self.plugin.ports.iter().any(|p| p.latency && !p.input) {
            self.quiet();
            self.core().instance.run(BLOCK)?;
            self.latency = self.late()?;
            self.start()?;
        }
        Ok(())
    }
    fn start(&self) -> Result<()> {
        let core = self.core();
        // What it was still at belongs to what was before.
        if *core.active() {
            core.instance.settle()?;
        }
        there(&self.main, move || core.start())
    }
    fn late(&mut self) -> Result<u32> {
        let ports = self.plugin.ports.iter().zip(&mut self.ports);
        let mut own = ports.filter(|(p, _)| p.latency && !p.input && p.kind == Kind::Control);
        let Some((_, memory)) = own.next() else {
            return Ok(0);
        };
        let late = memory.floats()[0].round();
        match (0. ..=LATEST as f32).contains(&late) {
            true => Ok(late as u32),
            false => Err(format!("a delay of {late} frames makes no sense").into()),
        }
    }
    /// Tells the ports that want it where the session is, wherever that is not where the
    /// last one leads to.
    fn tell(&mut self) {
        // It stays where it is while nothing plays.
        let goes = |s: &Spot, samples: i64| if s.plays { samples } else { 0 };
        // All of a list comes in the order of its samples.
        let mut notes = self.notes.drain(..).peekable();
        for (at, spot) in self.places.all() {
            while let Some(own) = notes.next_if(|s| s.at < *at) {
                sound(&self.plugin, &mut self.ports, &own);
            }
            let same = |(next, old): &(i64, Spot)| {
                let own = |s: &Spot| (s.tempo, s.count, s.unit, s.plays);
                // A bar can begin anew in the same meter.
                let long = 4. * f64::from(old.count) / f64::from(old.unit);
                let bar = old.bar + (spot.bars - old.bars) as f64 * long;
                let bars = (bar - spot.bar).abs() < 1e-6;
                next + goes(old, (*at).into()) == spot.frame && own(old) == own(spot) && bars
            };
            if !self.told.as_ref().is_some_and(same) {
                let ports = self.plugin.ports.iter().zip(&mut self.ports);
                let own = ports.filter(|(p, _)| p.place && p.input);
                for (port, memory) in own {
                    if matches!(port.kind, Kind::Events(room) if room > 0) {
                        memory.place((*at).into(), spot, self.rate);
                    }
                }
            }
            self.told = Some((spot.frame - goes(spot, (*at).into()), *spot));
        }
        notes.for_each(|own| sound(&self.plugin, &mut self.ports, &own));
        if let Some((next, last)) = &mut self.told {
            *next += goes(last, BLOCK as i64);
        }
    }
    /// Empties all but the controls.
    fn quiet(&mut self) {
        for (port, memory) in self.plugin.ports.iter().zip(&mut self.ports) {
            match port.kind {
                Kind::Audio | Kind::Voltage => memory.floats().fill(0.),
                Kind::Events(_) => memory.no_events(),
                Kind::Control => {}
            }
        }
    }
}
/// Puts a note where the plug-in listens for them.
fn sound(plugin: &Plugin, ports: &mut [Memory], own: &Strike) {
    let to = plugin.ports.iter().zip(ports);
    let to = to.filter(|(p, _)| p.notes && matches!(p.kind, Kind::Events(room) if room > 0));
    if let Some(midi) = own.midi() {
        to.take(1)
            .for_each(|(_, memory)| memory.midi(own.at.into(), midi));
    }
}
/// Puts the sound of a track into one port or into two.
fn enter(ports: &mut [Memory], to: &[usize], from: &[Frame; BLOCK]) {
    for (side, n) in to.iter().enumerate() {
        let own = ports[*n].floats().iter_mut().zip(from);
        match to.len() {
            1 => own.for_each(|(x, f)| *x = (f[0] + f[1]) / 2.),
            _ => own.for_each(|(x, f)| *x = f[side]),
        }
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
        if let Some(n) = self.knobs.iter().position(|k| k.id == id) {
            self.put(n, value);
        }
    }
    fn ride(&mut self, knob: usize, _: usize, value: f64) {
        let line = self.lines.get(knob).copied().flatten();
        if let (Some(knob), Some(n)) = (self.knobs.get_mut(knob), line) {
            knob.now = value;
            self.ports[n].floats()[0] = value as f32;
        }
    }
    fn rides_within(&self) -> bool {
        // A port has one value for all of a block.
        false
    }
    fn place(&mut self, places: &Places) {
        self.places = *places;
    }
    fn accepts_notes(&self) -> bool {
        self.plugin
            .ports
            .iter()
            .any(|p| p.input && p.notes && matches!(p.kind,Kind::Events(room) if room>0))
    }
    fn strike(&mut self, own: &Strike) {
        self.notes.push(*own);
    }
    fn run(&mut self, audio: &mut [Frame; BLOCK]) -> Result<()> {
        if let Some(why) = self.broken.take() {
            return Err(why.into());
        }
        self.quiet();
        enter(&mut self.ports, &self.ways[0], audio);
        if let Some(side) = self.side.take() {
            enter(&mut self.ports, &self.key, &side);
        }
        self.tell();
        self.core().instance.run(BLOCK)?;
        let sides = match self.ways[1][..] {
            [left, right] => [left, right],
            _ => [self.ways[1][0]; 2],
        };
        for (side, n) in sides.into_iter().enumerate() {
            let from = self.ports[n].floats().iter();
            from.zip(&mut *audio).for_each(|(x, f)| f[side] = *x);
        }
        self.latency = self.late()?;
        self.show_values();
        Ok(())
    }
    fn key(&self) -> Option<String> {
        self.plugin.key().map(|k| key_name(k.1.as_bytes()))
    }
    fn hear(&mut self, key: Option<&[Frame; BLOCK]>) {
        self.side = key.copied();
    }
    fn check(&self) -> Result<()> {
        self.line.check()
    }
    fn door(&mut self) -> Option<brotools_hosting::Door> {
        let own = (self.plugin.uri.clone(), self.installed.folder.clone());
        let (face, values) = (self.plugin.face.clone(), self.values.clone());
        let (rate, talk) = (self.rate as u32, self.line.talk.clone());
        let core = Arc::downgrade(&self.core());
        Some(self.line.door(&self.main, move || {
            let (face, own, values) = (face.clone(), own.clone(), values.clone());
            let (core, talk) = (core.clone(), talk.clone());
            Some(Box::new(move || {
                let core = core.upgrade().ok_or(ENDED)?;
                let window = Window::new(face?, own, rate, values, talk);
                Ok(Box::new(Kept {
                    window,
                    _core: core,
                }) as Box<dyn View>)
            }))
        }))
    }
    fn news(&mut self, to: &mut Vec<News>) {
        let mut room = TAKES;
        while let Some(said) = self.line.said(&mut room) {
            match said {
                Said::Hand(_, hand) => self.heed(hand),
                Said::Pane(number, pane) => {
                    if pane != Pane::Open {
                        self.held.clear();
                        self.news.push(News::Hand(HandMove::AllOff));
                    }
                    self.news.push(News::Window(number, pane));
                }
            }
        }
        if self.line.open {
            self.show_values();
        }
        let over = |h: &mut (u32, Option<Instant>)| h.1.is_some_and(|t| t.elapsed() > RESTS);
        // The rest has its turn with the next look, so there is always room.
        for (port, _) in self.held.extract_if(.., over).take(TAKES) {
            let id = self.plugin.ports[port as usize].id;
            self.news.push(News::Hand(HandMove::Off(id)));
        }
        to.append(&mut self.news);
    }
    fn reset(&mut self) {
        // The next block tells.
        self.told = None;
        self.broken = self.start().err().map(|e| e.to_string());
    }
    fn save(&mut self) {
        self.waits = Some((self.core().instance.asked(), Instant::now() + WAITS));
    }
    fn saved(&mut self) -> Option<Saved> {
        if let Some((asked, until)) = self.waits {
            let core = self.core();
            let before = core.instance.asked();
            let done = core.instance.is_done(asked);
            // An answer can lead to more work, which is part of it as well.
            let after = core.instance.asked();
            if done && after == before {
                self.waits = None;
                self.say();
            } else if Instant::now() >= until {
                self.waits = None;
                let why = "its state is incomplete, as its work does not end in time";
                return Some(Saved::Failed(why.into()));
            } else if done {
                self.waits = Some((after, until));
            }
        }
        let saved = match self.saved.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Saved::Failed(ENDED.into()),
            Ok((saved, installed)) => {
                self.installed = installed;
                saved
            }
        };
        self.saved = None;
        Some(saved)
    }
}
/// The window goes before the plug-in does.
struct Kept {
    window: Window,
    _core: Arc<Core>,
}
impl View for Kept {
    fn open(&mut self, show: &Show) -> Result<Opened> {
        self.window.open(show)
    }
    fn attach(&mut self, frame: &super::frame::Frame) -> Result<()> {
        self.window.attach(frame)
    }
    fn scale(&mut self, by: f32) {
        self.window.scale(by);
    }
    fn fit(&mut self, size: Size, asked: bool) -> Size {
        self.window.fit(size, asked)
    }
    fn wants(&mut self) -> Option<Size> {
        self.window.wants()
    }
    fn turn(&mut self) {
        self.window.turn();
    }
    fn is_gone(&mut self) -> bool {
        self.window.is_gone()
    }
    fn close(&mut self) {
        self.window.close();
    }
}
impl Audio {
    /// What its window is to show of the controls.
    fn show_values(&mut self) {
        let ports = self.plugin.ports.iter().zip(&mut self.ports);
        for ((port, memory), shown) in ports.zip(&*self.values) {
            if port.kind == Kind::Control {
                shown.store(memory.floats()[0].to_bits(), Relaxed);
            }
        }
    }
    /// Sets one of the controls, by its place.
    fn put(&mut self, n: usize, value: f64) {
        let line = self.lines.get(n).copied().flatten();
        if let Some((knob, line)) = self.knobs.get_mut(n).zip(line)
            && !knob.kind.shows
            && value.is_finite()
        {
            knob.now = knob.fits(value);
            self.ports[line].floats()[0] = knob.now as f32;
        }
    }
    /// Takes what a hand did in the window to a port.
    fn heed(&mut self, hand: HandMove) {
        let (HandMove::On(port) | HandMove::To(port, _) | HandMove::Off(port)) = hand else {
            return;
        };
        let Some(n) = self.heads.get(port as usize).copied().flatten() else {
            return;
        };
        let id = self.knobs[n].id;
        let at = self.held.iter().position(|h| h.0 == port);
        match (hand, at) {
            (HandMove::Off(_), None) => {}
            (HandMove::Off(_), Some(at)) => {
                self.held.swap_remove(at);
                self.news.push(News::Hand(HandMove::Off(id)));
            }
            (HandMove::On(_), Some(at)) => self.held[at].1 = None,
            (_, Some(at)) => {
                let since = &mut self.held[at].1;
                *since = since.map(|_| Instant::now());
            }
            (_, None) if self.held.len() < KNOBS => {
                let moves = matches!(hand, HandMove::To(..));
                self.held.push((port, moves.then(Instant::now)));
                self.news.push(News::Hand(HandMove::On(id)));
            }
            _ => return,
        }
        if let HandMove::To(_, value) = hand {
            self.put(n, value);
            let to = HandMove::To(id, self.knobs[n].now);
            self.news.push(News::Hand(to));
        }
    }
    /// Has the main thread ask it for its state.
    fn say(&mut self) {
        let (answer, answered) = sync_channel(1);
        let core = self.core();
        let own = self.knobs.iter().filter_map(|k| {
            let port = self.port(k.id)?;
            Some((self.plugin.ports[port].symbol.clone(), k.now as f32))
        });
        let own = own.collect::<Vec<_>>();
        let installed = self.installed.clone();
        // Save and verify on the helper main thread. Only a successful
        // answer changes which file is pinned for the next save.
        let call = Box::new(move || {
            let saved = core
                .instance
                .save(STATE)
                .map(|all| installed.snapshot(&(own, all)));
            let _ = answer.send(match saved {
                Ok((all, next)) if all.len() <= STATE => (Saved::State(all.into()), next),
                Ok(_) => (Saved::Failed("its state is too large".into()), installed),
                Err(e) => (Saved::Failed(e.to_string()), installed),
            });
        });
        // If it has ended, `saved` tells.
        let _ = self.main.send(Word::Call(call));
        self.saved = Some(answered);
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        // It ends on the main thread, behind all that was sent before, and its ports lead
        // somewhere until then. If that thread is gone there is no place where it could.
        let _ = self.main.send(Word::Hide(None));
        let all = (self.core.take(), std::mem::take(&mut self.ports));
        let end = Box::new(move || {
            let (core, ports) = all;
            drop(core);
            drop(ports);
        });
        if let Err(e) = self.main.send(Word::Call(end)) {
            std::mem::forget(e);
        }
    }
}

#[test]
fn changed_preset_file_follows_the_installed_bundle() -> Result<()> {
    use std::{ffi::CString, fs};
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Bank.lv2");
    let moved = temp.path().join("Moved.lv2");
    fs::create_dir_all(folder.join("Data"))?;
    let path = |folder: &Path, name: &str| -> Result<Vec<u8>> {
        let root = folder.canonicalize()?;
        Ok(
            CString::new(root.join(name).to_str().ok_or("invalid fixture path")?)?
                .into_bytes_with_nul(),
        )
    };
    let original = "Data/first";
    let next = "Data/second";
    fs::write(folder.join(original), b"before")?;
    fs::write(folder.join(next), b"after")?;
    let key = "urn:test:wave";
    let uri = "urn:test:unit";
    let old = path(&folder, original)?;
    let saved = lv2::AssetBudget::default()
        .capture(&folder, &old)?
        .ok_or("no initial reference")?;
    let retained = Assets::from([(key.to_owned(), (old, saved))]);
    let changed = (
        vec![],
        vec![(key.to_owned(), PATH.to_owned(), 1, path(&folder, next)?)],
    );
    let files = Arc::new(Installed {
        folder: folder.clone(),
        uri: uri.into(),
        known: retained,
    });
    // Unsupported replacements keep their original bytes. In particular,
    // a prior absolute session cannot start trusting returned paths.
    let raw = write(&changed, &Assets::new());
    let legacy = Arc::new(Installed {
        folder: folder.clone(),
        uri: uri.into(),
        known: Assets::new(),
    });
    assert_eq!(legacy.snapshot(&changed).0, raw);
    for (new_key, kind, flags) in [
        ("urn:test:other", PATH, 1),
        (key, PATH, 3),
        (key, "urn:test:custom", 1),
    ] {
        let mut opaque = changed.clone();
        opaque.1[0].0 = new_key.to_owned();
        opaque.1[0].1 = kind.to_owned();
        opaque.1[0].2 = flags;
        assert_eq!(files.snapshot(&opaque).0, write(&opaque, &Assets::new()));
    }
    let other = temp.path().join("Other.lv2");
    fs::create_dir(&other)?;
    fs::write(other.join("table"), b"after")?;
    let outside = path(&other, "table")?;
    let sibling = Arc::new(Installed {
        folder: folder.clone(),
        uri: uri.into(),
        known: Assets::from([(key.to_owned(), (outside.clone(), b":sibling:".to_vec()))]),
    });
    assert_eq!(sibling.snapshot(&changed).0, raw);
    let reject = |name: Vec<u8>| {
        let mut opaque = changed.clone();
        opaque.1[0].3 = name;
        let (saved, kept) = files.snapshot(&opaque);
        assert!(Arc::ptr_eq(&kept, &files));
        assert_eq!(saved, write(&opaque, &Assets::new()));
    };
    for invalid in [
        outside,
        path(&folder, "Data/../Data/second")?,
        path(&folder, "missing")?,
        b"Data/second\0".to_vec(),
        b"not terminated".to_vec(),
    ] {
        reject(invalid);
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(folder.join(next), folder.join("link"))?;
        reject(path(&folder, "link")?);
    }
    // A retained digest must agree before adding a new reference to
    // the same state. Do not refresh it from different file contents.
    let mut pair = changed.clone();
    pair.1.push((
        "urn:test:keep".into(),
        PATH.into(),
        1,
        path(&folder, original)?,
    ));
    let mut known = files.known.clone();
    known.insert("urn:test:keep".into(), known[key].clone());
    let combined = Arc::new(Installed {
        folder: folder.clone(),
        uri: uri.into(),
        known,
    });
    let mixed = combined.snapshot(&pair).0;
    assert_eq!(restore_state(&folder, uri, &mixed)?.0, pair);
    assert_eq!(read(&mixed).unwrap().1.len(), 2);
    fs::write(folder.join(original), b"edited")?;
    assert_eq!(combined.snapshot(&pair).0, write(&pair, &combined.known));
    assert!(restore_state(&folder, uri, &mixed).is_err());
    fs::write(folder.join(original), b"before")?;
    let (bytes, pinned) = files.snapshot(&changed);
    fs::write(folder.join(next), b"other")?;
    assert_eq!(pinned.snapshot(&changed).0, bytes);
    assert!(restore_state(&folder, uri, &bytes).is_err());
    fs::write(folder.join(next), b"after")?;
    assert!(
        bytes.starts_with(REFERENCES),
        "lost same-bundle file reference"
    );
    fs::rename(&folder, &moved)?;
    let (reopened, _) = restore_state(&moved, uri, &bytes)?;
    assert_eq!(reopened.1[0].3, path(&moved, next)?);
    fs::write(moved.join(next), b"other")?;
    assert!(restore_state(&moved, uri, &bytes).is_err());
    Ok(())
}

#[test]
fn installed_asset_references_follow_only_the_verified_file() -> Result<()> {
    use std::{ffi::CString, fs};
    let temp = tempfile::tempdir()?;
    let first = temp.path().join("First.lv2");
    let second = temp.path().join("Second.lv2");
    fs::create_dir_all(first.join("Data"))?;
    let name = "Data/sine table";
    let absolute = |bundle: &Path| -> Result<Vec<u8>> {
        let full = bundle.join(name).canonicalize()?;
        Ok(CString::new(full.to_str().ok_or("non-UTF8 fixture")?)?.into_bytes_with_nul())
    };
    fs::write(first.join(name), b"wave")?;
    let key = "urn:test:table".to_string();
    let original = absolute(&first)?;
    let mut budget = lv2::AssetBudget::default();
    let reference = budget
        .capture(&first, &original)?
        .ok_or("missing reference")?;
    let assets = Assets::from([(key.clone(), (original.clone(), reference.clone()))]);
    let state = (
        vec![("level".into(), 0.75)],
        vec![(key, PATH.into(), 1, original)],
    );
    let bytes = write(&state, &assets);
    let legacy = write(&state, &Assets::new());
    assert!(legacy.starts_with(HEAD));
    fs::rename(&first, &second)?;
    // An old absolute state remains byte for byte as it was.
    assert_eq!(restore_state(&second, "urn:test:plugin", &legacy)?.0, state);
    let (mut relocated, retained) = restore_state(&second, "urn:test:plugin", &bytes)?;
    assert_eq!(relocated.0, state.0);
    assert_eq!(relocated.1[0].3, absolute(&second)?);
    assert_eq!(write(&relocated, &retained), bytes);
    relocated.1[0].3 = b"new file\0".to_vec();
    assert_eq!(
        write(&relocated, &retained),
        write(&relocated, &Assets::new())
    );

    let asset = second.join(name);
    let sibling = temp.path().join("Other.lv2");
    fs::create_dir(&sibling)?;
    assert!(budget.capture(&sibling, &absolute(&second)?)?.is_none());
    for path in [
        "../Second.lv2/Data/sine table",
        "Data/../Data/sine table",
        "/outside",
        "C:/outside",
        "Data\\sine table",
        "Data//sine table",
        "Data",
    ] {
        let invalid = [&reference[..64], path.as_bytes()].concat();
        assert!(budget.resolve(&second, &invalid).is_err());
    }
    fs::write(&asset, b"wAve")?;
    assert!(restore_state(&second, "urn:test:plugin", &bytes).is_err());
    fs::File::create(&asset)?.set_len((64 << 20) + 1)?;
    assert!(budget.capture(&second, &absolute(&second)?)?.is_none());
    assert!(restore_state(&second, "urn:test:plugin", &bytes).is_err());
    fs::remove_file(&asset)?;
    assert!(restore_state(&second, "urn:test:plugin", &bytes).is_err());
    #[cfg(unix)]
    {
        let copy = second.join("Data/copy");
        fs::write(&copy, b"wave")?;
        std::os::unix::fs::symlink(copy, &asset)?;
        assert!(restore_state(&second, "urn:test:plugin", &bytes).is_err());
    }
    Ok(())
}
