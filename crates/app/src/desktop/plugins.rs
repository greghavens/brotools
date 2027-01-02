//! Plug-in windows. Knob moves reach a running player directly. Changes to the
//! chain itself prepare the session again and can overlap the running player.
use super::*;
use brotools_engine::plugins::{
    CATALOG, Foreign, Impulse, Insert, MAX_INSERTS, Param, Sequence, Spec, spec,
};
use faces::{Face, TALLEST};
use presets::{Origin, Params, Preset, Shelf};
use skin::*;
use window::plate;
mod tuner;

/// Keep the original client identities across construction of the next player.
pub(super) struct HostedEdit {
    effects: Vec<RetainedEffect>,
    trim: Option<TrimSlots>,
    scalar: Option<ScalarTail>,
    delay: usize,
}
struct TrimSlots {
    track: usize,
    delay: usize,
    slots: Vec<(usize, Arc<brotools_engine::plugins::Live>)>,
}
impl HostedEdit {
    // The longer path can hide latency added to or removed from the
    // shorter one. Check both ends of the edit independently.
    fn suffix(inserts: &[Insert], name: &str, rate: u32, unchanged: bool) -> bool {
        match inserts {
            [] => true,
            [effect] => {
                effect.role() == Some(brotools_engine::plugins::Role::Audio)
                    && !effect.bypass
                    && (effect.moves.is_empty()
                        || (unchanged
                            && (effect.can_pass_trim_automation()
                                || effect.can_pass_balance_automation())))
                    && effect.key.is_none()
                    && effect.foreign.is_none()
                    && effect.hardware.is_none()
                    && effect.outside.is_none()
                    && effect.original_state.is_none()
                    && effect.compatibility.is_none()
                    && effect.impulse.is_none()
                    && effect.sequence.is_none()
                    && brotools_engine::insert_latency(inserts, name, rate).ok() == Some(0)
            }
            [a, b] if unchanged => {
                // Position is evaluated at each compensated input frame.
                // Each moving Trim needs its own tick and smoothed gains.
                // Two fixed Trims still use the existing fallback.
                let allowed = match (a.plugin.as_str(), b.plugin.as_str()) {
                    ("trim", "balance") | ("balance", "trim") => true,
                    ("trim", "trim") => !a.moves.is_empty() || !b.moves.is_empty(),
                    _ => false,
                };
                allowed
                    && inserts.iter().all(|i| {
                        i.suspended.is_empty()
                            && Self::suffix(std::slice::from_ref(i), name, rate, true)
                    })
            }
            _ => false,
        }
    }
    fn retain(&mut self, plugs: &brotools_hosting::Plugs, kept: &[Insert]) -> Option<usize> {
        use brotools_engine::plugins::Host;
        let mut delay = 0usize;
        for old in kept {
            let f = old.foreign.as_ref()?;
            if old.bypass
                || !old.moves.is_empty()
                || old.key.is_some()
                || old.hardware.is_some()
                || old.outside.is_some()
                || f.instrument
                || !f.automated.is_empty()
                || !plugs.is_open(f.instance)
            {
                return None;
            }
            let host = plugs.hosting(f.instance)?;
            if host.is_shown()
                || host.is_outdated()
                || host.accepts_notes()
                || self
                    .effects
                    .iter()
                    .any(|prior| Arc::ptr_eq(&prior.host, &host))
            {
                return None;
            }
            let clients = host.statuses();
            let [first] = clients.as_slice() else {
                return None;
            };
            if !first.is_processing() || !RetainedEffect::healthy(first) {
                return None;
            }
            delay = delay.checked_add(host.latency())?;
            self.effects.push(RetainedEffect {
                host,
                first: first.clone(),
            });
        }

        // Delays add in series. Direct paths play in parallel and the
        // shorter path is compensated up to the longest one.
        self.delay = self.delay.max(delay);
        Some(delay)
    }
    pub(super) fn independent(&self, player: &mut Player) -> bool {
        player.latency() == self.delay
            && self.effects.iter().all(RetainedEffect::independent)
            && self.scalar.as_ref().is_none_or(|tail| {
                player.aligned_scalar_path(tail.track, tail.delay)
                    && tail.matches(&tail.running)
                    && tail.matches(&player.controls())
            })
            && self
                .trim
                .as_ref()
                .is_none_or(|plan| player.plan_trim_slots(plan.track, plan.delay, &plan.slots))
    }
}

/// Validate both actual racks on the control thread. Only a moving
/// Trim needs the separate clock and gain transfer.
struct ScalarTail {
    track: usize,
    delay: usize,
    first: usize,
    running: brotools_engine::plugins::Controls,
    settings: Box<[Insert]>,
}
impl ScalarTail {
    fn matches(&self, controls: &brotools_engine::plugins::Controls) -> bool {
        let Some(tail) = controls
            .get(self.track)
            .and_then(|slots| slots.get(self.first..))
        else {
            return false;
        };
        tail.len() == self.settings.len()
            && tail
                .iter()
                .zip(&self.settings)
                .enumerate()
                .all(|(index, (slot, setting))| {
                    slot.as_ref().is_some_and(|live| {
                        if setting.can_pass_trim_automation() {
                            live.reads_trim_at(setting, self.first + index, self.delay)
                        } else {
                            live.unchanged_scalar_at(setting, self.delay)
                        }
                    })
                })
    }
}

struct RetainedEffect {
    host: Arc<brotools_hosting::Hosting>,
    first: Arc<brotools_hosting::Status>,
}
impl RetainedEffect {
    fn healthy(client: &brotools_hosting::Status) -> bool {
        client.state() == brotools_hosting::State::Running
            && client.missed() == 0
            && client.restarts() == 0
    }
    fn independent(&self) -> bool {
        // Hosting::far allocates independent rings and a keeper for a
        // second player. A seat handed over from a retired player does
        // not count. Keep serial follow unless both clients are present.
        let clients = self.host.statuses();
        let [first, second] = clients.as_slice() else {
            return false;
        };
        Arc::ptr_eq(first, &self.first)
            && !Arc::ptr_eq(first, second)
            && first.is_processing()
            // No samples have entered the successor yet. Renderer::prime
            // waits for player readiness before feeding all its helpers.
            // An already processing second client belongs to another mix.
            && !second.is_processing()
            && clients.iter().all(|s| Self::healthy(s))
            && !self.host.is_shown()
            && !self.host.is_outdated()
    }
}

/// The strip with the track, the settings and the switches.
/// With the row of the key input and of what it stands in for.
const HEADER: egui::Vec2 = vec2(453., 84.);
const ROW: f32 = 24.;

/// The open plug-in windows. One of them is the target, whose place the next
/// plug-in takes.
#[derive(Default)]
pub(super) struct Racks {
    pub guitar: bool,
    pub open: Vec<Rack>,
    target: Option<u64>,
    next: u64,
    /// The pointer holds a control in one of them.
    held: bool,
    /// The windows that plug-ins of others have themselves.
    pub owns: own_windows::Owns,
    /// Where the next change puts things, when that is known.
    pub plan: Option<Trail>,
    /// Only for a structural edit to an already playing chain.
    pub editing_chain: bool,
    /// A hosted processor may only render one block for a given device turn.
    pub serial_chain: bool,
    /// Only while applying the first hosted instrument on a MIDI strip.
    pub opening_instrument: Option<usize>,
    /// Copied settings of a plug-in of somebody else.
    pub hosted: Option<Foreign>,
    /// One that is asked for its settings.
    pub wanted: Option<host_presets::Wanted>,
    /// What those bring along to choose from.
    pub brought: host_presets::Brought,
    /// The operations counted when a held control and when timed listening
    /// in one window began. Each stays one step to undo.
    gesture: Option<u64>,
    audition: Option<(u64, u64)>,
    pub shelf: Shelf,
}
/// Where every insert went, by its old track and place. An insert that is
/// still the one it was, with the settings it had, keeps its file.
#[derive(Clone, Default)]
pub(super) struct Trail(Vec<Option<(usize, Chain)>>);
type Chain = Vec<Option<(usize, bool)>>;
impl Trail {
    pub fn new(doc: &Session) -> Self {
        let chain =
            |t: &brotools_engine::Track| (0..t.inserts.len()).map(|i| Some((i, true))).collect();
        let all = doc.tracks.iter().enumerate();
        Self(all.map(|(n, t)| Some((n, chain(t)))).collect())
    }
    /// Where a track went.
    pub fn track(&self, old: usize) -> Option<usize> {
        self.0.get(old)?.as_ref().map(|t| t.0)
    }
    /// Where an insert went.
    pub fn insert(&self, track: usize, slot: usize) -> Option<(usize, usize)> {
        let (to, chain) = self.0.get(track)?.as_ref()?;
        Some((*to, chain.get(slot)?.as_ref()?.0))
    }
    /// Whether the insert at this place of this track is the one that was there before,
    /// with the settings it had.
    pub fn stays(&self, track: usize, slot: usize) -> bool {
        let mut own = self.0.iter().flatten().filter(|t| t.0 == track);
        own.any(|(_, chain)| chain.get(slot) == Some(&Some((slot, true))))
    }
    /// Go on by all that this one went.
    pub fn join(&mut self, next: &Self) {
        for track in &mut self.0 {
            let Some((at, chain)) = track else { continue };
            let Some(Some((to, places))) = next.0.get(*at) else {
                *track = None;
                continue;
            };
            for slot in chain {
                *slot = slot.and_then(|(i, same)| {
                    let (i, still) = places.get(i).copied().flatten()?;
                    Some((i, same && still))
                });
            }
            *at = *to;
        }
    }
    /// Go on by one operation, which changes no more than one place of a chain.
    pub fn step(&mut self, places: &[Option<usize>], old: &Session, new: &Session) {
        for track in &mut self.0 {
            let Some((at, chain)) = track else { continue };
            let Some(to) = places.get(*at).copied().flatten() else {
                *track = None;
                continue;
            };
            let next = moved(&old.tracks[*at].inserts, &new.tracks[to].inserts);
            for slot in chain {
                *slot = slot.and_then(|(i, same)| {
                    let (i, still) = next.get(i).copied().flatten()?;
                    Some((i, same && still))
                });
            }
            *at = to;
        }
    }
}
/// Whether the last operation is the one that began at this count.
fn goes_on(began: Option<u64>, now: u64) -> bool {
    began.is_some_and(|n| now == n + 1)
}
/// Where one operation took the inserts of a chain, and which are surely the
/// same with everything they had.
fn moved(old: &[Insert], new: &[Insert]) -> Chain {
    let grows = new.len() > old.len();
    let (few, many) = if grows { (old, new) } else { (new, old) };
    if few.len() + 1 == many.len() {
        let pairs = few.iter().zip(many);
        let head = pairs.take_while(|(a, b)| a == b).count();
        let pairs = few.iter().rev().zip(many.iter().rev());
        let first = few.len() - pairs.take_while(|(a, b)| a == b).count();
        // One of these came or went. If they are several, they are all equal.
        if first <= head {
            let place = |i: usize| match grows {
                true if i < first => Some((i, true)),
                true => Some((i + usize::from(i >= head), i >= head)),
                false if i < first => Some((i, true)),
                false if i > head => Some((i - 1, true)),
                false => (i < head).then_some((i, false)),
            };
            return (0..old.len()).map(place).collect();
        }
    }
    // Moves over time are no settings.
    let same = |a: &Insert, b: &Insert| {
        let still = |i: &Insert| i.still().into_owned();
        still(a).is_alike(&still(b))
    };
    let mut free = vec![true; new.len()];
    let mut map = vec![None; old.len()];
    let rules: [&dyn Fn(usize, usize) -> bool; 4] = [
        &|i, n| i == n && old[i] == new[n],
        &|i, n| old[i] == new[n],
        // One of others of which only the curves changed.
        &|i, n| i == n && old[i].foreign.is_some() && same(&old[i], &new[n]),
        // Another setting, or a fresh one of the same kind.
        &|i, n| i == n && !old[i].plugin.is_empty() && old[i].plugin == new[n].plugin,
    ];
    for rule in rules {
        for (i, to) in map.iter_mut().enumerate().filter(|m| m.1.is_none()) {
            if let Some(n) = (0..new.len()).find(|&n| free[n] && rule(i, n)) {
                *to = Some((n, same(&old[i], &new[n])));
                free[n] = false;
            }
        }
    }
    map
}
#[derive(Clone, Default)]
pub(super) struct Rack {
    pub id: u64,
    pub track: usize,
    pub slot: usize,
    /// The settings of a plug-in of somebody else.
    pub hosted: host_presets::Hosted,
    /// Whether that one has its own window, or sliders here.
    pub own: own_windows::Own,
    /// One of its menus is open.
    tall: bool,
    /// What it shows of the drum machine.
    drums: drum_steps::Shown,
    tuner: tuner::Panel,
    /// Deepest recent gain reduction, falling back between updates.
    meter: f32,
    /// The running processor the meter belongs to.
    source: usize,
    pub question: Option<Question>,
    browser: Option<Browser>,
    sound: sounds::Sound,
}
#[derive(Clone)]
pub(super) struct Automation {
    track: Option<u64>,
    inserts: Vec<Insert>,
    slot: usize,
    rows: Vec<Vec<(riding::What, String, bool)>>,
    changes: Vec<(riding::What, bool)>,
    error: String,
}
impl Automation {
    fn show(&mut self, ui: &mut egui::Ui) {
        ui.strong("Plug-In Automation");
        ui.horizontal_wrapped(|ui| {
            for (i, rows) in self.rows.iter().enumerate() {
                if !rows.is_empty() {
                    ui.selectable_value(&mut self.slot, i, format!("Insert {}", tracks::letter(i)));
                }
            }
        });
        ui.label(self.inserts[self.slot].title());
        let mut all = None;
        ui.horizontal(|ui| {
            if ui.button("Add All").clicked() {
                all = Some(true);
            }
            if ui.button("Remove All").clicked() {
                all = Some(false);
            }
        });
        egui::ScrollArea::vertical()
            .id_salt(self.slot)
            .max_height(145.)
            .show(ui, |ui| {
                for (what, name, was) in &self.rows[self.slot] {
                    let mut on = self
                        .changes
                        .iter()
                        .find(|c| c.0 == *what)
                        .map_or(*was, |c| c.1);
                    if let Some(set) = all {
                        on = set;
                    }
                    if ui.checkbox(&mut on, name).changed() || all.is_some() {
                        self.changes.retain(|c| c.0 != *what);
                        if on != *was {
                            self.changes.push((*what, on));
                        }
                    }
                }
            });
        if self.changes.iter().any(|c| !c.1) {
            ui.colored_label(
                ORANGE,
                "Removing a control also removes its automation points.",
            );
        }
    }
}
#[derive(Clone)]
pub(super) enum Question {
    Automation(Box<Automation>),
    Name {
        typed: String,
        error: String,
    },
    /// Whether to go on without the answer of a plug-in.
    Stale(Box<host_presets::Stale>),
    /// Whether a settings file of a plug-in of somebody else goes.
    Erase {
        name: String,
        error: String,
    },
    /// The file as it was when the question came up.
    Delete {
        preset: Preset,
        error: String,
    },
}
/// The list of settings, for listening through them.
#[derive(Clone)]
struct Browser {
    /// None shows every folder.
    folder: Option<String>,
    step: bool,
    seconds: f32,
    since: f64,
}
impl Rack {
    /// What was going on here concerned another insert or other settings.
    fn rest(&mut self) {
        (self.question, self.browser) = (None, None);
        self.sound = Default::default();
    }
    fn listen(&mut self, live: Option<&brotools_engine::plugins::Live>) {
        let fresh = live.map_or(0., |l| l.take_reduction());
        let source = live.map_or(0, |l| std::ptr::from_ref(l) as usize);
        if source == self.source {
            self.meter = fresh.min(self.meter * 0.9);
        } else {
            // What this slot collected while nobody watched is old news.
            self.source = source;
            self.meter = 0.;
        }
    }
}
impl Racks {
    #[cfg(test)]
    pub fn pretend(&mut self) {
        self.show(0, 0);
        self.open[0].question = Some(Question::Name {
            typed: String::new(),
            error: String::new(),
        });
    }
    #[cfg(test)]
    pub fn pretend_deletion(&mut self) {
        self.show(0, 0);
        self.open[0].question = Some(Question::Delete {
            preset: Preset::pretend(),
            error: String::new(),
        });
    }
    /// Whether one of the windows asks for a name or an answer.
    pub fn asks(&self) -> bool {
        self.open.iter().any(|r| r.question.is_some())
    }
    fn show(&mut self, track: usize, slot: usize) {
        let old = self.open.iter().position(|r| Some(r.id) == self.target);
        let id = match old {
            Some(at) => self.open.remove(at).id,
            None => {
                self.next += 1;
                self.next
            }
        };
        // One window for each insert.
        self.open.retain(|r| (r.track, r.slot) != (track, slot));
        self.target = Some(id);
        self.open.push(Rack {
            id,
            track,
            slot,
            ..Rack::default()
        });
    }
    /// One more window, which is not the target.
    pub fn beside(&mut self, track: usize, slot: usize) {
        if !self.open.iter().any(|r| (r.track, r.slot) == (track, slot)) {
            self.next += 1;
            self.open.push(Rack {
                id: self.next,
                track,
                slot,
                ..Rack::default()
            });
        }
    }
    fn close(&mut self, id: u64) {
        self.open.retain(|r| r.id != id);
        if self.target == Some(id) {
            self.target = None;
        }
    }
    /// Another session begins.
    pub fn clear(&mut self) {
        self.guitar = false;
        self.open.clear();
        self.target = None;
        (self.gesture, self.audition) = (None, None);
        self.shelf.clear();
        self.owns.forget();
    }
    /// Works out where the inserts go, unless that is known, ahead of `follow`.
    pub fn foresee(&mut self, places: &[Option<usize>], old: &Session, new: &Session) {
        self.plan.get_or_insert_with(|| {
            let mut trail = Trail::new(old);
            trail.step(places, old, new);
            trail
        });
    }
    /// Windows and settings follow their inserts. Returns where those went.
    pub fn follow(&mut self, places: &[Option<usize>], old: &Session, new: &Session) -> Trail {
        (self.gesture, self.audition) = (None, None);
        self.foresee(places, old, new);
        let trail = self.plan.take().unwrap_or_default();
        self.open.retain_mut(|rack| {
            let Some(Some((track, chain))) = trail.0.get(rack.track) else {
                return false;
            };
            rack.track = *track;
            match chain.get(rack.slot) {
                Some(Some((slot, same))) => {
                    rack.slot = *slot;
                    if !same {
                        // The list stays open and no longer goes on by itself.
                        rack.question = None;
                        rack.sound = Default::default();
                        rack.browser.iter_mut().for_each(|b| b.step = false);
                    }
                }
                // Another plug-in took its place.
                Some(None) if chain.len() == new.tracks[*track].inserts.len() => rack.rest(),
                Some(None) => return false,
                // The place after the last one.
                None => {}
            }
            true
        });
        self.shelf.follow(|t, i| {
            let (track, chain) = trail.0.get(t)?.as_ref()?;
            let (slot, same) = chain.get(i).copied().flatten()?;
            same.then_some((*track, slot))
        });
        let target = |id: &u64| self.open.iter().any(|r| r.id == *id);
        self.target = self.target.filter(target);
        trail
    }
    /// One window for each insert. The target stays, or else the newest.
    fn part(&mut self, doc: &Session) {
        for rack in &mut self.open {
            let count = doc.tracks.get(rack.track).map_or(0, |t| t.inserts.len());
            // The place after the last plug-in takes a new one.
            rack.slot = rack.slot.min(count.min(MAX_INSERTS - 1));
        }
        let mut taken = Vec::new();
        let mut order = self.open.iter().collect::<Vec<_>>();
        order.sort_by_key(|r| (Some(r.id) != self.target, std::cmp::Reverse(r.id)));
        let mut keep = Vec::new();
        for rack in order {
            if !taken.contains(&(rack.track, rack.slot)) {
                taken.push((rack.track, rack.slot));
                keep.push(rack.id);
            }
        }
        self.open.retain(|r| keep.contains(&r.id));
    }
    /// This window turns to another place, which is its own from now on.
    fn turn(&mut self, rack: &mut Rack, track: usize, slot: usize) {
        (rack.track, rack.slot) = (track, slot);
        rack.rest();
        let there = |r: &Rack| r.id != rack.id && (r.track, r.slot) == (track, slot);
        if let Some(other) = self.open.iter().find(|r| there(r)).map(|r| r.id) {
            if self.target == Some(other) {
                self.target = Some(rack.id);
            }
            self.open.retain(|r| r.id != other);
        }
    }
    /// What is moved next is another step.
    pub fn part_gesture(&mut self) {
        self.gesture = None;
    }
    /// One move of a control is one step to undo, however long it takes.
    pub fn holding(&self) -> bool {
        self.held || self.owns.holding()
    }
}
/// A change to the chain, as opposed to a change of one control.
pub(super) enum Change {
    /// A plug-in for the place after the last one.
    Add(&'static str),
    Replace(usize, &'static str),
    /// One of others, in this place or behind the last.
    Found(Option<usize>, Box<Insert>),
    Remove(usize),
    Swap(usize, usize),
    Key(usize, Option<String>),
    Sound(usize, Option<Impulse>),
    Structural(usize, &'static Param, f32),
    Settings(usize, Params, Option<Box<Sequence>>),
    /// The same plug-in of somebody else with other settings.
    Hosted(usize, Box<Insert>),
    /// The patterns of the drum machine.
    Steps(usize, Box<Sequence>),
}
pub(super) fn automation_keys(keys: egui::Modifiers) -> Option<bool> {
    let view = egui::Modifiers::COMMAND | start::START;
    if start::exact(keys, view) {
        Some(false)
    } else if start::exact(keys, view | egui::Modifiers::ALT) {
        Some(true)
    } else {
        None
    }
}
pub(super) fn automation_click(ui: &egui::Ui) -> Option<bool> {
    if !ui.is_enabled() {
        return None;
    }
    ui.input(|i| {
        if !i.pointer.primary_clicked() {
            return None;
        }
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } => Some(*modifiers),
                _ => None,
            })
            .and_then(automation_keys)
    })
}
/// What was asked for in a plug-in window, besides moving its controls.
enum Wish {
    Hosted(host_presets::Ask),
    Track(usize),
    Slot(usize),
    Chain(Change),
    Target,
    Safe(bool),
    Automation,
    ApplyAutomation,
    Parameter(u32, bool),
    Enable(Vec<riding::What>, bool),
    Compare,
    Take(Preset),
    /// The next one while listening through the list by itself.
    Hear(Preset),
    Step(isize),
    Browse,
    Save,
    SaveAs,
    Copy,
    Paste,
    Import,
    Delete,
    Lock(bool),
    SetDefault,
    UseDefault(bool),
    InSession(bool),
    Root,
    Sound(sounds::Ask),
}

impl Studio {
    pub(super) fn rack_at(&self, track: usize, slot: usize) -> Option<u64> {
        self.rack
            .open
            .iter()
            .find(|r| (r.track, r.slot) == (track, slot))
            .map(|r| r.id)
    }
    pub(super) fn toggle_rack_at(&mut self, track: usize, slot: usize) {
        if self.rack.asks() || self.rack.holding() {
            return;
        }
        if let Some(id) = self.rack_at(track, slot) {
            if !self.reveals() {
                self.rack.close(id);
            }
        } else {
            self.open_rack_at(track, slot)
        }
    }
    pub(super) fn open_rack_at(&mut self, track: usize, slot: usize) {
        let here = |r: &Rack| (r.track, r.slot) == (track, slot);
        if self.reveals() && self.rack.open.iter().any(here) {
            return;
        }
        self.rack.show(track, slot);
    }
    /// Something outside the main window holds a control.
    pub(super) fn holding(&self) -> bool {
        self.surfaces.holding() || self.rack.holding() || self.sends.holding()
    }
    pub(super) fn update_inserts(&mut self) {
        let Some(doc) = &self.doc else { return };
        self.publish_inserts();
        if let Some((_, count)) = self.playback.as_ref().and_then(|p| p.count.as_ref()) {
            self.counted.wire(doc, &self.click, count);
        }
        self.ears.rewire(&self.riding.staged(doc), self.cursor);
        self.ears.retry();
        self.hosts.follow(self.doc.as_ref());
    }
    /// Has the player hear each plug-in as it is by now, all at once. Controls that
    /// are held, or were written since the player was made, stand where they are.
    fn publish_inserts(&self) {
        let (Some(doc), Some(play)) = (&self.doc, &self.playback) else {
            return;
        };
        let take = self.tape.live.as_ref();
        for (i, (track, live)) in doc.tracks.iter().zip(play.inserts.iter()).enumerate() {
            for (slot, (insert, live)) in track.inserts.iter().zip(live).enumerate() {
                let Some(live) = live else { continue };
                let heard = match take {
                    Some(take) => take.heard(i, &track.insert_heard(insert)),
                    None => self.riding.insert_now(doc, i, slot, self.cursor),
                };
                live.update(&self.click.heard(&heard));
            }
        }
    }
    /// The same once a frame, while the window has to lead any of them.
    pub(super) fn lead_inserts(&mut self) {
        let leads = self.doc.as_ref().is_some_and(|d| self.riding.leads(d));
        if leads && self.tape.live.is_none() {
            self.publish_inserts();
        }
    }
    pub(super) fn native_chain(doc: &Session) -> bool {
        doc.tracks.iter().flat_map(|t| &t.inserts).all(|i| {
            i.foreign.is_none()
                && i.outside.is_none()
                && i.hardware.is_none()
                && spec(&i.plugin).is_some()
        })
    }
    // No helper may be driven by both live players. When retiring the
    // only hosted insert the outgoing player is its sole audio client.
    // The completed successor must still pass native_chain and ready.
    fn outgoing_chain(&self, doc: &Session, track: usize, change: &Change) -> bool {
        if Self::native_chain(doc) {
            return true;
        }
        let slot = match change {
            Change::Remove(slot) => *slot,
            Change::Replace(slot, id) if spec(id).is_some() => *slot,
            _ => return false,
        };
        let Some(plugs) = self.hosts.plugs() else {
            return false;
        };
        let Some(old) = doc.tracks.get(track).and_then(|t| t.inserts.get(slot)) else {
            return false;
        };
        let Some(kept) = &old.foreign else {
            return false;
        };
        if !plugs.fits(kept.instance, old.key.is_some()) {
            return false;
        }
        Self::otherwise_native(doc, old)
    }
    /// A processor on only one side of a handoff can run while the
    /// other player renders, provided all remaining inserts are native.
    pub(super) fn otherwise_native(doc: &Session, only: &Insert) -> bool {
        doc.tracks.iter().flat_map(|t| &t.inserts).all(|insert| {
            insert.hardware.is_none()
                && insert.outside.is_none()
                && (std::ptr::eq(insert, only)
                    || (insert.foreign.is_none() && spec(&insert.plugin).is_some()))
        })
    }
    pub(super) fn ready_chain(&self, doc: &Session) -> bool {
        let Some(plugs) = self.hosts.plugs() else {
            return false;
        };
        !plugs.lays_any()
            && doc.tracks.iter().flat_map(|t| &t.inserts).all(|insert| {
                insert.hardware.is_none()
                    && insert.outside.is_none()
                    && match &insert.foreign {
                        Some(kept) => plugs.fits(kept.instance, insert.key.is_some()),
                        None => spec(&insert.plugin).is_some(),
                    }
            })
    }
    /// Edit a single built-in effect at the end of a direct hosted chain.
    /// Retain every hosted client, including those on the unedited path.
    pub(super) fn hosted_edit(&self, next: &Session) -> Option<HostedEdit> {
        let before = self.doc.as_ref()?;
        let play = self.playback.as_ref()?;
        if self.retiring.is_some()
            || play.stamp != self.hosts.stamp()
            || !self.ears.is_quiet()
            || !self.played_tracks().is_empty()
            || self.riding.holds_plugins()
            || before.grouping.uncompensated
            || next.grouping.uncompensated
            || next.sample_rate != before.sample_rate
            || next.tracks.len() != before.tracks.len()
        {
            return None;
        }
        let plugs = self.hosts.plugs()?;
        let mut chain = HostedEdit {
            effects: Vec::new(),
            trim: None,
            scalar: None,
            delay: 0,
        };
        let mut paths = 0;
        let mut changed = false;
        let mut retained_tail = false;
        for (n, (t, after)) in before.tracks.iter().zip(&next.tracks).enumerate() {
            if self.arm.ready(n) || !t.props.outlets.is_empty() || !after.props.outlets.is_empty() {
                return None;
            }
            if t.inserts.is_empty() && after.inserts.is_empty() {
                continue;
            }
            paths += 1;
            if paths > 3
                || t.inserts.is_empty()
                || t.inserts.len() > MAX_INSERTS
                || t.kind() != brotools_engine::Kind::Audio
                || after.kind() != t.kind()
                || !self.direct_playback(before, n)
                || !self.direct_playback(next, n)
                || !t.props.delay.is_plain()
                || !after.props.delay.is_plain()
                || t.props.automation.mode.writes()
                || after.props.automation.mode.writes()
            {
                return None;
            }
            let count = t.inserts.iter().take_while(|i| i.foreign.is_some()).count();
            let (prefix, old) = t.inserts.split_at(count);
            let same = t.inserts == after.inserts;
            if prefix.is_empty() || !HostedEdit::suffix(old, &t.name, before.sample_rate, same) {
                return None;
            }
            let delay = chain.retain(plugs, prefix)?;
            if same {
                // The replacement carries one native rack. A second
                // unchanged peer may only contribute its hosted prefix.
                if !old.is_empty() {
                    if retained_tail {
                        return None;
                    }
                    retained_tail = true;
                }
                // Single Trim retains its existing path. Paired slots
                // also require the exact prepared tail on both players.
                let scalar = match old {
                    [] => false,
                    [slot] if slot.plugin == "trim" => false,
                    [slot] if slot.plugin == "balance" => true,
                    [_, _] => true, // suffix verified both identities
                    _ => return None,
                };
                if scalar || old.first().is_some_and(Insert::is_ridden) {
                    if self.looped(self.cursor).is_some()
                        || t.props.automation.mode != brotools_engine::AutomationMode::Read
                        || after.props.automation.mode != brotools_engine::AutomationMode::Read
                        || before.grouping.saturation.enabled
                        || next.grouping.saturation.enabled
                        || self.riding.leads(before)
                        || self.holding()
                    {
                        return None;
                    }
                    if scalar {
                        // Equal point values can come from a newly installed
                        // curve. Require the same lanes before preparing the
                        // new rack, then check both racks against these IDs.
                        if !old.iter().zip(&after.inserts[count..]).all(|(a, b)| {
                            a.moves.iter().all(|(id, line)| {
                                b.moves
                                    .get(id)
                                    .is_some_and(|other| Arc::ptr_eq(line, other))
                            })
                        }) {
                            return None;
                        }
                        let tail = ScalarTail {
                            track: n,
                            delay,
                            first: count,
                            running: play.inserts.clone(),
                            settings: old.into(),
                        };
                        if !tail.matches(&tail.running) {
                            return None;
                        }
                        chain.scalar = Some(tail);
                    }
                    let mut slots = Vec::new();
                    for (index, insert) in old.iter().enumerate() {
                        if insert.can_pass_trim_automation() {
                            let slot = count + index;
                            let active = play.inserts.get(n)?.get(slot)?.as_ref()?;
                            slots.push((slot, active.clone()));
                        }
                    }
                    if !slots.is_empty() {
                        chain.trim = Some(TrimSlots {
                            track: n,
                            delay,
                            slots,
                        });
                    }
                }
            } else {
                let (current, new) = after.inserts.split_at_checked(count)?;
                if changed
                    || prefix != current
                    || after.inserts.len() > MAX_INSERTS
                    || !HostedEdit::suffix(new, &t.name, before.sample_rate, false)
                {
                    return None;
                }
                changed = true;
            }
        }
        // Compare the full delay after checking both prefixes. A shorter
        // peer's local Trim clock runs ahead of its final master pad.
        if (chain.scalar.is_some() || chain.trim.is_some())
            && play.linear_delay != Some(chain.delay)
        {
            return None;
        }
        changed.then_some(chain)
    }
    pub(super) fn timeline_instrument(&self, doc: &Session, track: usize) -> bool {
        self.direct_playback(doc, track) && self.inputs.thru_off && doc.tracks[track].midi.is_some()
    }
    fn direct_playback(&self, doc: &Session, track: usize) -> bool {
        let Some(t) = doc.tracks.get(track) else {
            return false;
        };
        t.frozen.is_none()
            && doc.is_active(track)
            && t.props.outlets.is_empty()
            && !t.props.input_only.0
            && t.input.is_none()
            && t.routing.output.is_none()
            && t.routing.sends.is_empty()
            && t.props.groups.is_empty()
            && t.props.within.is_none()
            && t.take.is_none()
            && !self.arm.ready(track)
            && !self.rendering()
            && self.collection.is_none()
            && !self.suites.busy()
            && self.playback.as_ref().is_some_and(|p| {
                p.count.is_none()
                    && p.clock().is_none()
                    // Only a successor sets begun. All players publish beats.
                    && p.ctrl.beats.load(std::sync::atomic::Ordering::Acquire) != 0
                    && !p.failed()
            })
            && self.part.is_none()
            && !self.paused
            && !self.aside
            && self.recording.is_none()
            && self.tape.live.is_none()
    }
    /// Change the chain as one operation. Returns whether there was a change.
    pub(super) fn change_chain(&mut self, track: usize, mut change: Change) -> Result<bool> {
        if let Change::Found(_, new) = &mut change {
            host_presets::begin(self.rack.shelf.root(), new)?;
        }
        let edit = matches!(
            change,
            Change::Add(_) | Change::Remove(_) | Change::Replace(..) | Change::Swap(..)
        );
        // A newly selected effect opens asynchronously. Use ordinary follow
        // so it can join after opening, just as on first play. Never prime
        // two renderers with the same audio client.
        let instrument = matches!(&change, Change::Found(None, insert)
            if insert.foreign.as_ref().is_some_and(|f| f.instrument && f.instance == 0)
            && !insert.bypass && insert.moves.is_empty())
            && self.doc.as_ref().is_some_and(|doc| {
                self.timeline_instrument(doc, track)
                    && doc.tracks[track].inserts.is_empty()
                    && Self::native_chain(doc)
                    && doc.tracks.iter().all(|t| t.props.outlets.is_empty())
            });
        let opening = matches!(&change, Change::Found(_, insert)
            if insert.foreign.as_ref().is_some_and(|f| (!f.instrument || instrument) && f.instance == 0)
            && insert.hardware.is_none() && insert.outside.is_none() && insert.key.is_none())
            && self.hosts.plugs().is_some();
        let moving = (edit || opening)
            && self.recording.is_none()
            && !self.paused
            && !self.aside
            && self.tape.live.is_none()
            && self.playback.as_ref().is_some_and(|p| p.clock().is_none());
        let blend = edit
            && moving
            && self
                .doc
                .as_ref()
                .is_some_and(|doc| self.outgoing_chain(doc, track, &change));
        let late = opening && moving && self.doc.as_ref().is_some_and(|doc| self.ready_chain(doc));
        self.rack.serial_chain =
            edit && moving && !blend && self.doc.as_ref().is_some_and(|doc| self.ready_chain(doc));
        self.rack.editing_chain = blend || self.rack.serial_chain;
        self.editing.carry = late || self.rack.editing_chain || matches!(change, Change::Steps(..));
        self.rack.opening_instrument = (late && instrument).then_some(track);
        let before = self.reshape(track, change);
        self.rack.opening_instrument = None;
        self.rack.editing_chain = false;
        self.rack.serial_chain = false;
        self.editing.carry = false;
        let before = before?;
        let changed = before.is_some();
        if let Some(before) = before {
            self.history.record(before);
        }
        Ok(changed)
    }
    /// Change the chain and return the session before, which is not recorded.
    /// Two equal inserts that trade places change nothing, and neither does a
    /// fresh one in place of another.
    fn reshape(&mut self, track: usize, change: Change) -> Result<Option<Session>> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        let turned = match &change {
            Change::Structural(i, p, value) => {
                let mut insert = next.tracks[track].inserts[*i].clone();
                insert.set(p, *value);
                Some((*i, insert))
            }
            Change::Settings(i, params, sequence) => {
                let insert = next.tracks[track].inserts[*i].clone();
                let params = params.clone();
                Some((
                    *i,
                    Insert {
                        params,
                        sequence: sequence.clone(),
                        ..insert
                    },
                ))
            }
            _ => None,
        };
        // Controls move their group.
        if let Some((slot, insert)) = turned {
            groups::set_insert(&mut next, track, slot, insert);
        }
        let list = &mut next.tracks[track].inserts;
        let idle = match &change {
            Change::Swap(a, b) => list[*a] == list[*b],
            Change::Replace(i, id) => list[*i] == self.rack.shelf.fresh(id),
            Change::Sound(i, sound) => list[*i].impulse == *sound,
            _ => false,
        };
        if idle {
            return Ok(None);
        }
        let mut trail = Trail::new(&before);
        let map = trail.0[track].as_mut().map(|t| &mut t.1);
        let map = map.ok_or("this track is gone")?;
        match change {
            Change::Add(id) => list.push(self.rack.shelf.fresh(id)),
            Change::Replace(i, id) => {
                list[i] = self.rack.shelf.fresh(id);
                map[i] = None;
            }
            Change::Hosted(i, new) => list[i] = *new,
            Change::Steps(i, new) => list[i].sequence = Some(new),
            Change::Found(at, new) => match at {
                Some(i) => {
                    list[i] = *new;
                    map[i] = None;
                }
                None => list.push(*new),
            },
            Change::Remove(i) => {
                list.remove(i);
                map.insert(i, None);
                map.pop();
            }
            Change::Swap(a, b) => {
                list.swap(a, b);
                map.swap(a, b);
            }
            Change::Key(i, key) => list[i].key = key,
            Change::Sound(i, sound) => list[i].impulse = sound,
            Change::Structural(..) | Change::Settings(..) => {}
        }
        self.rack.plan = Some(trail);
        let done = self.refresh(next, self.path.clone(), self.pool.clone());
        self.rack.plan = None;
        done.map(|()| Some(before))
    }
    /// The folder of the session, once it has one of its own.
    fn session_folder(&self) -> Option<PathBuf> {
        let own = !self.unsaved && !self.path.as_os_str().is_empty();
        own.then(|| self.path.parent().map(Path::to_owned))?
    }
    /// Change controls without preparing the session again. The undo step
    /// closes when the pointer is released.
    pub(super) fn edit_insert(&mut self, track: usize, slot: usize, next: Insert) {
        self.begin_gesture();
        let now = self.history.revision();
        // A control surface may have closed the step while the pointer is down.
        let goes_on = self.mix_before.is_none() && goes_on(self.rack.gesture, now);
        if !goes_on {
            self.rack.gesture = Some(now);
        }
        self.put_insert(track, slot, next, !goes_on);
    }
    /// Whatever else was set until now is a step of its own.
    pub(super) fn begin_gesture(&mut self) {
        if self.rack.gesture.is_none() {
            self.commit_pending_mix();
            self.rack.gesture = Some(self.history.revision());
        }
    }
    fn put_insert(&mut self, track: usize, slot: usize, next: Insert, step: bool) {
        let Some(doc) = &mut self.doc else { return };
        if doc.tracks[track].holds_insert(slot) {
            self.status = format!(
                "Error · {} is frozen. Unfreeze it to edit it.",
                doc.tracks[track].name
            );
            return;
        }
        // The step to undo has to know where each control stood.
        if let Some(plugs) = self.hosts.plugs() {
            hosts::explain(plugs, doc, track, slot, &next);
        }
        if step && self.mix_before.is_none() {
            self.mix_before = Some(doc.clone());
        }
        groups::set_insert(doc, track, slot, next);
        self.recovery.changed();
        self.update_inserts();
    }
    /// Take up other settings. Those heard one after the other in timed
    /// listening are one step to undo.
    fn settle(
        &mut self,
        rack: &Rack,
        params: Params,
        sequence: Option<Box<Sequence>>,
        timed: bool,
    ) -> Result<()> {
        self.commit_pending_mix();
        let now = self.history.revision();
        let began = self.rack.audition.filter(|a| timed && a.0 == rack.id);
        let goes_on = goes_on(began.map(|a| a.1), now);
        let began = began.filter(|_| goes_on).unwrap_or((rack.id, now));
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let insert = &doc.tracks[rack.track].inserts[rack.slot];
        let reshapes = spec(&insert.plugin).is_some_and(|s| presets::reshapes(s, insert, &params));
        if reshapes || insert.sequence != sequence {
            let before = self.reshape(rack.track, Change::Settings(rack.slot, params, sequence))?;
            if let Some(before) = before.filter(|_| !goes_on) {
                self.history.record(before);
            }
        } else {
            let next = Insert {
                params,
                ..insert.clone()
            };
            self.put_insert(rack.track, rack.slot, next, !goes_on);
            self.commit_pending_mix();
        }
        // Without a change there is no step to go on with.
        let recorded = self.history.revision() == began.1 + 1;
        self.rack.audition = (timed && recorded).then_some(began);
        Ok(())
    }
    /// Play through this file, or through none. Trouble is told in the window.
    fn load_sound(&mut self, rack: &mut Rack, file: Option<&Path>) {
        rack.sound = Default::default();
        let doc = self.doc.as_ref();
        let now = doc.and_then(|d| d.tracks[rack.track].inserts.get(rack.slot));
        let now = now.and_then(|i| i.impulse.as_ref());
        let sound = file.map(|f| self.sound(now, f)).transpose();
        let done = sound.and_then(|s| self.change_chain(rack.track, Change::Sound(rack.slot, s)));
        if let Err(e) = done {
            rack.sound.refused = Some(format!("Not loaded: {e}"));
        }
    }
    fn guitar_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.rack.guitar {
            return None;
        }
        let Some(doc) = self.doc.as_ref() else {
            self.rack.guitar = false;
            return None;
        };
        let shell = window::Shell {
            id: egui::Id::new("Guitar rack"),
            title: "Guitar",
            size: vec2(330., 352.),
            least: vec2(280., 180.),
        };
        let selected = self.chosen();
        let mut clicked = None;
        let (open, key) = window::show(ctx, &shell, |ui| {
            egui::Frame::NONE.inner_margin(10).show(ui,|ui|{
                let Some(&track)=selected.first().filter(|_|selected.len()==1) else {
                    ui.label("Select one track to see its amp, pedals and tuner.");
                    return;
                };
                let t=&doc.tracks[track];
                ui.heading(&t.name);
                ui.separator();
                egui::ScrollArea::vertical().show(ui,|ui|{
                    let mut count=0;
                    for (slot,insert) in t.inserts.iter().enumerate(){
                        if !matches!(insert.plugin.as_str(),"tuner"|"drive"|"amp"|"chorus"|"flanger"|"tapeecho") || insert.outside.is_some() || insert.foreign.is_some(){continue}
                        count+=1;
                        ui.horizontal(|ui|{
                            ui.monospace(format!("{:02}",slot+1));
                            let button=egui::Button::new(insert.title()).selected(self.rack_at(track,slot).is_some());
                            if ui.add_enabled(free && !self.rack.asks() && !self.rack.holding(),button).clicked(){
                                clicked=Some((track,slot));
                            }
                            if insert.bypass {ui.label("Bypassed");}
                        });
                    }
                    if count==0 {
                        ui.label("Add Bro Amp, Chromatic Tuner or a guitar pedal from the track’s insert menu.");
                    } else {
                        ui.separator();
                        ui.label("Select a processor to open or close its controls. Store or recall settings in the Clip List.");
                    }
                });
            });
        });
        self.rack.guitar = open;
        if open && let Some((track, slot)) = clicked {
            self.toggle_rack_at(track, slot);
        }
        key
    }
    /// Every open plug-in window. Returns a key pressed in one of them.
    pub(super) fn plugin_windows(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        let busy = std::mem::take(&mut self.rack.held)
            || self.surfaces.holding()
            || self.mix_before.is_some()
            || ctx.input(|i| i.pointer.primary_down());
        if let Some(doc) = &self.doc {
            self.rack.part(doc);
        }
        self.poll_hosted(ctx);
        let guitar = self.guitar_window(ctx, free);
        let ids = self.rack.open.iter().map(|r| r.id).collect::<Vec<_>>();
        let mut pressed = guitar;
        for id in ids {
            let mut open = self.rack.open.iter();
            let Some(mut rack) = open.find(|r| r.id == id).cloned() else {
                continue;
            };
            let (stays, key) = self.plugin_window(ctx, free, busy, &mut rack);
            pressed = pressed.or(key);
            if !stays {
                self.rack.close(id);
            } else if let Some(old) = self.rack.open.iter_mut().find(|r| r.id == id) {
                *old = rack;
            }
        }
        if !self.rack.holding() && !self.surfaces.holding() {
            self.rack.gesture = None;
        }
        pressed
    }
    fn plugin_window(
        &mut self,
        ctx: &egui::Context,
        free: bool,
        busy: bool,
        rack: &mut Rack,
    ) -> (bool, Option<Action>) {
        let Some(doc) = &self.doc else {
            return (false, None);
        };
        let Some(track) = doc.tracks.get(rack.track) else {
            return (false, None);
        };
        let insert = self
            .riding
            .insert_shown(doc, rack.track, rack.slot, self.cursor);
        let session = self.session_folder();
        if let Some(Question::Delete { preset, .. }) = &rack.question
            && preset.foreign(session.as_deref())
        {
            // The session went elsewhere, and the file did not.
            rack.question = None;
        }
        let mut shelf = std::mem::take(&mut self.rack.shelf);
        let origin = insert
            .as_ref()
            .map(|i| shelf.origin((rack.track, rack.slot), i, session.as_deref()));
        let playing = self.playback.as_ref().map(|p| &p.inserts);
        let lane = match self.ears.hears(rack.track) {
            true => self.ears.controls(rack.track),
            false => playing.and_then(|all| all.get(rack.track)),
        };
        let live = lane.and_then(|l| l.get(rack.slot)?.as_deref());
        rack.listen(live);
        let tunes = insert.as_ref().is_some_and(|i| i.plugin == "tuner");
        if tunes {
            rack.tuner.listen(
                ctx,
                live.filter(|_| !self.paused || self.ears.hears(rack.track)),
            );
        }
        let s = insert.as_ref().filter(|i| i.hardware.is_none());
        let s = s.and_then(|i| spec(&i.plugin));
        let face =
            s.map(|s| Face::for_channels(s, track.insert_channels(rack.slot, doc.sample_rate)));
        let own = insert.as_ref().is_some_and(|i| i.foreign.is_some());
        let bare = match (own, rack.own.sliders) {
            (true, true) => 260.,
            // A menu or a question would have no room in the bar alone.
            (true, false) if rack.tall || rack.question.is_some() => 260.,
            (true, false) => 0.,
            _ => 96.,
        };
        let bare = vec2(HEADER.x, bare);
        let inside = if tunes {
            vec2(632., 300.)
        } else {
            face.as_ref().map_or(bare, |f| f.size)
        };
        let plugs = self.hosts.plugs().cloned();
        let files = s.is_some_and(|s| s.impulse);
        let drums = s.is_some_and(|s| s.id == "drums");
        let row = match (files, drums) {
            (true, _) => sounds::HIGH,
            (_, true) => drum_steps::BAR_HIGH,
            _ => 0.,
        };
        let inside = match drums && rack.drums.steps {
            true => vec2(drum_steps::WIDE, drum_steps::HIGH),
            false => inside,
        };
        let named = insert.as_ref().is_some_and(|i| i.compatibility.is_some());
        let high = match own || named || s.is_some_and(|s| s.keyed) {
            true => HEADER.y,
            false => HEADER.y - ROW,
        };
        let mut size = vec2(inside.x.max(HEADER.x), high + row + inside.y.min(TALLEST));
        if matches!(rack.question, Some(Question::Automation(_))) {
            size.y = size.y.max(420.);
        }
        let title = match &insert {
            Some(i) => format!("{} · {}", track.name, i.title()),
            None => format!("{} · Insert {}", track.name, tracks::letter(rack.slot)),
        };
        let shell = window::Shell {
            id: egui::Id::new("plug-in").with(rack.id),
            title: &title,
            size,
            least: vec2(size.x, size.y.min(high + 150.)),
        };
        let hosting = insert.as_ref().and_then(|i| {
            let plugs = plugs.as_ref()?;
            plugs.hosting(i.foreign.as_ref()?.instance)
        });
        let kept = insert.as_ref().and_then(|i| i.foreign.as_ref());
        let known = kept.zip(plugs.as_ref());
        let brought = known.and_then(|(own, plugs)| self.rack.brought.of(plugs, own));
        if kept.is_some() && brought.is_none() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let runs = match kept {
            Some(own) => hosts::word(plugs.as_ref(), own, doc.is_active(rack.track)),
            None if s.is_some() => "Native",
            None if insert.as_ref().is_some_and(|i| i.hardware.is_some()) => "I/O",
            None => "Offline",
        };
        let mut look = Look {
            doc,
            rack,
            s,
            origin: origin.as_ref(),
            shelf: &mut shelf,
            session: session.as_deref(),
            target: self.rack.target,
            copied: self.rack.hosted.is_some(),
            runs,
            knobs: hosting.as_ref().map(|h| h.knobs()),
            key: hosting.and_then(|h| h.key().map(Into::into)),
            brought: brought.as_ref(),
        };
        let mut next = insert.clone();
        let (mut wish, mut held, mut alt) = (None, false, false);
        let (mut stays, key) = window::show(ctx, &shell, |ui| {
            alt = ui.input(|i| i.modifiers.alt);
            look.rack.tall = egui::Popup::is_any_open(ui.ctx());
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let width = ui.available_width().max(size.x);
            let (top, _) = ui.allocate_exact_size(vec2(width, high), egui::Sense::hover());
            ui.add_enabled_ui(free, |ui| {
                wish = look.header(ui, top, next.as_mut()).or(wish.take());
                if files {
                    let sound = next.as_ref().and_then(|i| i.impulse.as_ref());
                    let known = &mut look.rack.sound;
                    let ask = sounds::row(ui, sound, known, &self.path, doc.sample_rate);
                    wish = ask.map(Wish::Sound).or(wish.take());
                }
                let mut steps = None;
                if let Some(insert) = next.as_ref().filter(|_| drums) {
                    steps = drum_steps::bar(ui, insert, &mut look.rack.drums);
                }
                let rest = egui::ScrollArea::vertical().auto_shrink(false);
                let high = ui.available_height().min(inside.y);
                rest.max_height(high).show(ui, |ui| {
                    wish = match (&face, s, next.as_mut()) {
                        (_, Some(s), Some(insert)) if tunes => {
                            look.rack.tuner.show(ui, s, insert);
                            None
                        }
                        (_, _, Some(insert)) if drums && look.rack.drums.steps => {
                            steps = drum_steps::grid(ui, insert, look.rack.drums).or(steps.take());
                            None
                        }
                        (Some(face), Some(s), Some(insert)) => {
                            let depth = look.rack.meter;
                            let shortcut = automation_click(ui).and_then(|enable| {
                                face.automation_at(ui, s, insert)
                                    .map(|id| Wish::Parameter(id, enable))
                            });
                            if shortcut.is_some() {
                                ui.disable();
                            }
                            let settled = face.show(ui, s, insert, depth, doc.sample_rate);
                            let slot = look.rack.slot;
                            shortcut.or_else(|| {
                                settled.map(|(p, v)| Wish::Chain(Change::Structural(slot, p, v)))
                            })
                        }
                        (_, _, Some(insert)) if insert.foreign.is_some() => {
                            if look.rack.own.sliders {
                                hosts::slider_controls(ui, insert, plugs.as_ref(), true)
                                    .map(|(id, enable)| Wish::Parameter(id, enable))
                            } else {
                                None
                            }
                        }
                        (_, _, insert) => {
                            words(ui, insert.as_deref());
                            None
                        }
                    }
                    .or(wish.take());
                });
                let slot = look.rack.slot;
                let steps = steps.map(|new| Wish::Chain(Change::Steps(slot, Box::new(new))));
                wish = steps.or(wish.take());
                wish = look.question(ui, wish.take());
                wish = look.keys(ui).or(wish.take());
            });
            held = free && ui.input(|i| i.pointer.primary_down());
        });
        let every = !stays && alt;
        // The list rests while a question is open or a control is held.
        let calm = free && look.rack.question.is_none();
        let (browsing, other) = look.browse(ctx, calm, busy || held);
        let key = key.or(other);
        self.rack.shelf = shelf;
        let timed = rack.browser.as_ref().is_some_and(|b| b.step);
        if !timed && self.rack.audition.is_some_and(|a| a.0 == rack.id) {
            self.rack.audition = None;
        }
        if every {
            // Alt-click on the close box closes them all.
            self.rack.open.clear();
        }
        self.rack.held |= held;
        if !free {
            // What was held when a take or a dialog began is let go unheard.
            return (stays, key);
        }
        let wish = wish.or(browsing);
        let hand = riding::Hand::Plugin(rack.id);
        if let (Some(old), Some(next)) = (&insert, next)
            && *old != next
        {
            let last = std::mem::replace(&mut self.riding.hand, hand);
            self.turn_plugs(rack.track, rack.slot, &next);
            self.riding.hand = last;
        }
        if !held {
            self.let_go(|h, _| h == hand);
        }
        if let Some(wish) = wish {
            match self.grant(rack, wish, origin, session.as_deref()) {
                Ok(open) => stays &= open,
                Err(e) => match &mut rack.question {
                    Some(
                        Question::Name { error, .. }
                        | Question::Delete { error, .. }
                        | Question::Erase { error, .. },
                    ) => {
                        *error = e.to_string();
                    }
                    Some(Question::Automation(draft)) => draft.error = e.to_string(),
                    Some(Question::Stale(_)) | None => self.status = format!("Error · {e}"),
                },
            }
        }
        (stays, key)
    }
    fn automation_choices(&self, at: usize, slot: Option<usize>) -> Result<(usize, Question)> {
        let track = self
            .doc
            .as_ref()
            .and_then(|d| d.tracks.get(at))
            .ok_or("Choose a track")?;
        let rows = track
            .inserts
            .iter()
            .enumerate()
            .map(|(n, insert)| {
                let knobs = insert
                    .foreign
                    .as_ref()
                    .and_then(|f| self.hosts.plugs()?.hosting(f.instance).map(|h| h.knobs()));
                riding::plugs::all_choices(track, n, knobs.as_ref().map(|k| &k[..]))
            })
            .collect::<Vec<_>>();

        let slot = slot
            .filter(|&i| rows.get(i).is_some_and(|r| !r.is_empty()))
            .or_else(|| rows.iter().position(|r| !r.is_empty()))
            .ok_or("No plug-in controls can be automated on this track")?;
        Ok((
            slot,
            Question::Automation(Box::new(Automation {
                track: track.props.mark.id(),
                inserts: track.inserts.clone(),
                slot,
                rows,
                changes: vec![],
                error: String::new(),
            })),
        ))
    }
    pub(super) fn ask_automation(&mut self, at: usize) -> Result<()> {
        let (slot, question) = self.automation_choices(at, None)?;
        self.rack.beside(at, slot);
        let rack = self
            .rack
            .open
            .iter_mut()
            .find(|r| r.track == at && r.slot == slot)
            .ok_or("No plug-in window")?;
        match rack.question {
            None => rack.question = Some(question),
            Some(Question::Automation(_)) => {}
            Some(_) => return Err("Finish the open dialog on this insert first".into()),
        }
        Ok(())
    }
    /// Do what was asked. Returns whether the window stays open.
    fn grant(
        &mut self,
        rack: &mut Rack,
        wish: Wish,
        origin: Option<Origin>,
        session: Option<&Path>,
    ) -> Result<bool> {
        let (at, slot) = (rack.track, rack.slot);
        let foreign = self.doc.as_ref().and_then(|d| d.tracks.get(at));
        let foreign = foreign.and_then(|t| t.inserts.get(slot));
        let foreign = foreign.is_some_and(|i| i.foreign.is_some());
        let wish = match wish {
            // The answer to the question for a name.
            Wish::SaveAs if foreign => Wish::Hosted(host_presets::Ask::SaveAs(None)),
            wish => wish,
        };
        match wish {
            Wish::Hosted(ask) => {
                self.answer_hosted(rack, ask)?;
                return Ok(true);
            }
            Wish::Track(track) => {
                self.rack.turn(rack, track, 0);
                return Ok(true);
            }
            Wish::Slot(slot) => {
                self.rack.turn(rack, at, slot);
                return Ok(true);
            }
            Wish::Target => {
                let target = &mut self.rack.target;
                *target = (*target != Some(rack.id)).then_some(rack.id);
                return Ok(true);
            }
            Wish::Automation => {
                rack.question = Some(self.automation_choices(at, Some(slot))?.1);
                return Ok(true);
            }
            Wish::Parameter(id, enable) => {
                let what = riding::What::Plugin(u8::try_from(slot)?, id);
                let track = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.tracks.get(at))
                    .ok_or("Choose a track")?;
                if enable {
                    if track.inserts.get(slot).is_none_or(|i| i.foreign.is_none())
                        && !riding::plugs::choices(track, slot)
                            .iter()
                            .any(|p| p.0 == what)
                    {
                        return Err("This control cannot be automated".into());
                    }
                    self.enable_plugs(at, &[what], true)?;
                } else if what.has_lane(track) {
                    self.choose_track_view(at, Some(what));
                } else {
                    return Err("Enable automation for this control first".into());
                }
                return Ok(true);
            }
            Wish::ApplyAutomation => {
                let Some(Question::Automation(draft)) = &rack.question else {
                    return Ok(true);
                };
                let track = self
                    .doc
                    .as_ref()
                    .and_then(|d| d.tracks.get(at))
                    .ok_or("Choose a track")?;
                if track.props.mark.id() != draft.track || track.inserts != draft.inserts {
                    return Err("The inserts changed. Cancel and reopen Plug-In Automation.".into());
                }
                if !draft.changes.is_empty() {
                    self.apply_plug_choices(at, draft.changes.iter().copied())?;
                }
                rack.question = None;
                return Ok(true);
            }
            Wish::Enable(all, on) => {
                self.enable_plugs(at, &all, on)?;
                return Ok(true);
            }
            Wish::Safe(on) => {
                self.set_safe(at, brotools_engine::Part::Insert(slot), on)?;
                return Ok(true);
            }
            Wish::Chain(change) => {
                let removed = matches!(change, Change::Remove(_));
                let replaced = matches!(change, Change::Replace(..) | Change::Found(Some(_), _));
                let list = self.doc.as_ref().map(|d| &d.tracks[at].inserts);
                if let Change::Swap(from, to) = change
                    && list.is_some_and(|l| l[from] != l[to])
                {
                    rack.slot = to;
                }
                let changed = match self.change_chain(at, change) {
                    Ok(changed) => changed,
                    Err(e) => {
                        rack.slot = slot;
                        return Err(e);
                    }
                };
                if !changed {
                    return Ok(true);
                }
                if replaced {
                    rack.rest();
                }
                self.status = "Inserts updated".into();
                return Ok(!removed);
            }
            Wish::InSession(on) => {
                self.rack.shelf.save_in_session(on)?;
                return Ok(true);
            }
            Wish::Sound(ask) => {
                let sound = match ask {
                    sounds::Ask::Clear => None,
                    sounds::Ask::Choose => {
                        let dialog = FileDialog::new().add_filter("Audio files", &AUDIO[..5]);
                        let Some(file) = dialog.set_title("Sound File").pick_file() else {
                            return Ok(true);
                        };
                        Some(file)
                    }
                };
                self.load_sound(rack, sound.as_deref());
                return Ok(true);
            }
            Wish::Root => {
                let dialog = FileDialog::new().set_directory(self.rack.shelf.root());
                if let Some(root) = dialog.set_title("Root Settings Folder").pick_folder() {
                    self.rack.shelf.set_root(root)?;
                }
                return Ok(true);
            }
            _ => {}
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let track = doc.tracks.get(at).ok_or("this track is gone")?;
        let insert = track.inserts.get(slot).ok_or("choose a plug-in first")?;
        let s = spec(&insert.plugin).ok_or("this plug-in is not available here")?;
        let now = insert.params.clone();
        let steps = insert.sequence.clone();
        let empty = Sequence::default();
        let saved_steps = (s.id == "drums").then(|| steps.as_deref().unwrap_or(&empty));
        let mut origin = origin.ok_or("choose a plug-in first")?;
        let shelf = &mut self.rack.shelf;
        let (mut taken, mut timed) = (None, false);
        match wish {
            Wish::Compare => {
                let (params, sequence) = origin.compare(&now, &steps);
                self.settle(rack, params, sequence, false)?;
            }
            Wish::Take(preset) => taken = Some(preset),
            Wish::Hear(preset) => {
                timed = true;
                taken = Some(preset);
            }
            Wish::Step(by) => {
                let list = shelf.list(s, session);
                let old = list.iter().position(|p| p.same(&origin.preset));
                let count = list.len() as isize;
                let next = match (old, by > 0) {
                    (Some(n), _) => (n as isize + by).rem_euclid(count),
                    (None, true) => 0,
                    (None, false) => count - 1,
                };
                taken = list.get(next as usize).cloned();
            }
            Wish::Browse => {
                shelf.look_again();
                rack.browser = match rack.browser {
                    Some(_) => None,
                    None => Some(Browser {
                        folder: None,
                        step: false,
                        seconds: 5.,
                        since: 0.,
                    }),
                };
                return Ok(true);
            }
            Wish::Save if origin.file().is_some() => {
                match shelf.replace(s, &origin.preset, &now, saved_steps) {
                    Ok(saved) => origin = Shelf::start(s.id, saved),
                    // Another name keeps both.
                    Err(e) => {
                        rack.question = Some(Question::Name {
                            typed: String::new(),
                            error: e.to_string(),
                        });
                        return Ok(true);
                    }
                }
                self.status = format!("Saved {}", origin.preset.name);
            }
            Wish::Save | Wish::SaveAs => match &rack.question {
                Some(Question::Name { typed, .. }) => {
                    origin = Shelf::start(
                        s.id,
                        shelf.add(s, typed, &now, saved_steps, false, session)?,
                    );
                    rack.question = None;
                    self.status = format!("Saved {}", origin.preset.name);
                }
                _ => {
                    rack.question = Some(Question::Name {
                        typed: String::new(),
                        error: String::new(),
                    });
                    return Ok(true);
                }
            },
            Wish::Copy => {
                shelf.copy(s, &now);
                self.status = format!("Copied the settings of {}", s.name);
                return Ok(true);
            }
            Wish::Paste => {
                let params = shelf.copied(s).cloned();
                let params = params.ok_or("copy settings of this plug-in first")?;
                self.settle(rack, params, steps.clone(), false)?;
                return Ok(true);
            }
            Wish::Import => {
                let dialog = FileDialog::new().add_filter("Bro Tools settings", &["bropreset"]);
                let Some(file) = dialog.set_title("Import Settings").pick_file() else {
                    return Ok(true);
                };
                taken = Some(shelf.import(s, &file, session)?);
            }
            Wish::Delete => {
                let Some(Question::Delete { preset, .. }) = &rack.question else {
                    let preset = origin.file().ok_or("load these settings first")?;
                    rack.question = Some(Question::Delete {
                        preset: preset.clone(),
                        error: String::new(),
                    });
                    return Ok(true);
                };
                shelf.delete(s, preset)?;
                self.status = format!("Deleted {}", preset.name);
                // The sound stays, without a file to its name.
                if origin.preset.same(preset) {
                    origin.preset.detach();
                }
                rack.question = None;
            }
            Wish::Lock(locked) => {
                let preset = origin.file().ok_or("load these settings first")?;
                origin.preset = shelf.lock(s, preset, locked)?;
            }
            Wish::SetDefault => {
                shelf.set_own(s.id, &now)?;
                shelf.look_again();
                self.status = format!("Set the user default of {}", s.name);
                return Ok(true);
            }
            Wish::UseDefault(own) => {
                shelf.use_own(s.id, own)?;
                return Ok(true);
            }
            _ => return Ok(true),
        }
        if let Some(preset) = taken {
            let sequence = preset.sequence.clone().or(steps);
            self.settle(rack, preset.params.clone(), sequence.clone(), timed)?;
            origin = Shelf::start(s.id, preset);
            origin.baseline = sequence;
        }
        self.rack.shelf.came_from((at, slot), origin);
        Ok(true)
    }
}

/// What a face says when there are no controls to show.
fn words(ui: &mut egui::Ui, insert: Option<&Insert>) {
    egui::Frame::NONE.inner_margin(12).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.;
        match insert {
            Some(insert) => {
                ui.heading(insert.title());
                if insert.hardware.is_some() {
                    ui.label("Audio goes to your equipment on the outputs of this path, and comes back on the inputs with the same numbers. Setup > I/O has the path and its delay, on the page Insert.");
                } else {
                    ui.label("This plug-in is not available here. Audio passes through unchanged, and its settings stay with the session.");
                }
            }
            None => {
                ui.label("Choose a plug-in in the header above.");
            }
        }
    });
}
/// Everything the header shows.
struct Look<'a> {
    doc: &'a Session,
    rack: &'a mut Rack,
    s: Option<&'static Spec>,
    origin: Option<&'a Origin>,
    shelf: &'a mut Shelf,
    session: Option<&'a Path>,
    target: Option<u64>,
    /// Settings of a plug-in of somebody else were copied.
    copied: bool,
    /// Whether it runs, in a word.
    runs: &'static str,
    /// Its controls, as it is open now.
    knobs: Option<Arc<Vec<brotools_hosting::wire::Knob>>>,
    /// What its key input is called there, if it has one.
    key: Option<String>,
    /// What it brings along to choose from, once that is known.
    brought: Option<&'a Arc<host_presets::Told>>,
}
/// Plug-ins by what they do, as the families come in the catalog.
pub(super) fn families(ui: &mut egui::Ui, picked: Option<&str>) -> Option<&'static str> {
    let mut kinds: Vec<&str> = Vec::new();
    for s in CATALOG {
        if !kinds.contains(&s.family) {
            kinds.push(s.family);
        }
    }
    let mut chosen = None;
    for kind in kinds {
        let name = match kind {
            "eq" => "EQ".to_owned(),
            _ => {
                let (first, rest) = kind.split_at(1);
                first.to_uppercase() + rest
            }
        };
        ui.menu_button(name, |ui| {
            for s in CATALOG.iter().filter(|s| s.family == kind) {
                let now = picked == Some(s.id);
                if ui.selectable_label(now, s.name).clicked() {
                    chosen = Some(s.id);
                    ui.close();
                }
            }
        });
    }
    chosen
}
impl Look<'_> {
    fn header(
        &mut self,
        ui: &mut egui::Ui,
        all: Rect,
        insert: Option<&mut Insert>,
    ) -> Option<Wish> {
        let at = |top: f32, left: f32, high: f32, wide: f32| {
            Rect::from_min_size(all.min + vec2(left, top), vec2(wide, high))
        };
        let mut wish = None;
        ui.painter().rect_filled(all, 0., BAR);
        let band = Rect::from_min_size(all.min, vec2(all.width(), 17.));
        ui.painter().rect_filled(band, 0., SHADE);
        for x in [134., 256., 298., 361.] {
            divider(ui, all.left() + x, all.top() + 1.0..=all.top() + 59.);
        }
        for (x, name) in [(8., "Track"), (141., "Preset"), (262., "Auto")] {
            let place = all.min + vec2(x, 9.);
            text(ui, place, Align2::LEFT_CENTER, 10., LABEL, name);
        }
        let track = &self.doc.tracks[self.rack.track];
        let press = tracks::field(ui, at(20., 7., 17., 98.), "Track", &track.name, true);
        window::choices(&press, |ui| {
            for n in self.doc.rows() {
                let t = &self.doc.tracks[n];
                if ui.selectable_label(n == self.rack.track, &t.name).clicked() {
                    wish = Some(Wish::Track(n));
                }
            }
        });
        let slot = self.rack.slot;
        let letter = tracks::letter(slot);
        let press = tracks::field(
            ui,
            at(20., 106., 17., 24.),
            "Insert Position",
            &letter,
            true,
        );
        window::choices(&press, |ui| {
            for n in 0..(track.inserts.len() + 1).min(MAX_INSERTS) {
                let name = track.inserts.get(n).map_or("no insert", Insert::title);
                let line = format!("{}   {name}", tracks::letter(n));
                if ui.selectable_label(n == slot, line).clicked() {
                    wish = Some(Wish::Slot(n));
                }
            }
            let (here, count) = (slot < track.inserts.len(), track.inserts.len());
            ui.separator();
            for (name, on, to) in [
                ("Move Earlier", here && slot > 0, slot.wrapping_sub(1)),
                ("Move Later", slot + 1 < count, slot + 1),
            ] {
                if ui.add_enabled(on, egui::Button::new(name)).clicked() {
                    wish = Some(Wish::Chain(Change::Swap(slot, to)));
                    ui.close();
                }
            }
        });
        let title = insert.as_deref().map_or("no insert", |i| i.title());
        let press = tracks::field(
            ui,
            at(38., 7., 17., 123.),
            "Plug-In",
            title,
            self.s.is_some() || insert.as_ref().is_some_and(|i| i.foreign.is_some()),
        );
        window::choices(&press, |ui| {
            let empty = insert.is_none();
            if ui.selectable_label(empty, "no insert").clicked() && !empty {
                wish = Some(Wish::Chain(Change::Remove(slot)));
            }
            ui.separator();
            if let Some(id) = families(ui, self.s.map(|s| s.id)) {
                wish = Some(Wish::Chain(match empty {
                    true => Change::Add(id),
                    false => Change::Replace(slot, id),
                }));
            }
            if let Some(new) = hosts::menu(ui, track.kind() == brotools_engine::Kind::Instrument) {
                let at = (!empty).then_some(slot);
                wish = Some(Wish::Chain(Change::Found(at, Box::new(new))));
            }
        });
        let Some(insert) = insert else { return wish };
        if let Some(asked) = self.settings(ui, all, insert) {
            wish = Some(asked);
        }
        if let Some(own) = &insert.foreign {
            self.rack.hosted.follow(own);
            let root = self.shelf.root();
            let ask = host_presets::header(
                ui,
                all,
                root,
                own,
                &self.rack.hosted,
                (self.copied, self.brought),
            );
            wish = ask.map(Wish::Hosted).or(wish);
            own_windows::choice(ui, all, &mut self.rack.own);
        }
        let knobs = self.knobs.as_ref().map(|k| &k[..]);
        let known = riding::plugs::all_choices(track, slot, knobs);
        let any = known.iter().any(|c| c.2);
        let help = "Plug-In Automation: choose the controls that are written";
        let face = Key::new("Automation", help).lit(any, RED);
        let face = face.enabled(!known.is_empty());
        let press = plate(ui, at(20., 262., 17., 32.), face, "Auto");
        if press.clicked() && automation_keys(window::click_keys(&press)) == Some(true) {
            return Some(Wish::Enable(known.iter().map(|c| c.0).collect(), true));
        }
        window::choices(&press, |ui| {
            if ui.button("Plug-In Automation…").clicked() {
                wish = Some(Wish::Automation);
            }
            for (name, on) in [("Enable All", true), ("Disable All", false)] {
                if ui.button(name).clicked() {
                    let every = known.iter().map(|c| c.0).collect();
                    wish = Some(Wish::Enable(every, on));
                }
            }
            ui.separator();
            for (what, name, on) in &known {
                let (what, on) = (*what, *on);
                if ui.selectable_label(on, name).clicked() {
                    wish = Some(Wish::Enable(vec![what], !on));
                }
            }
        });
        let help = "Automation Safe: no mode writes the controls of this plug-in";
        let face = Key::new("Automation Safe", help).lit(insert.safe, RED);
        if plate(ui, at(38., 262., 17., 32.), face, "Safe").clicked() {
            wish = Some(Wish::Safe(!insert.safe));
        }
        let face = Key::new("Effect Bypass", "Effect Bypass").lit(insert.bypass, ORANGE);
        let bypass = plate(ui, at(20., 305., 17., 50.), face, "Bypass");
        if bypass.clicked() {
            if let Some(enable) = automation_keys(window::click_keys(&bypass)) {
                wish = Some(Wish::Parameter(riding::plugs::BYPASSED, enable));
            } else {
                insert.bypass ^= true;
            }
        }
        let native = at(38., 305., 17., 50.);
        ui.painter().rect_filled(native, 2., EDGE);
        let ink = if self.runs == "Native" { HEAD } else { DIM };
        text(
            ui,
            native.center(),
            Align2::CENTER_CENTER,
            10.,
            ink,
            self.runs,
        );
        let lit = self.target == Some(self.rack.id);
        let place = Rect::from_min_size(pos2(all.right() - 21., all.top() + 20.), vec2(17., 17.));
        let help = "Target: the next plug-in opens in this window";
        let press = key(ui, place, Key::new("Target", help).lit(lit, PICKED));
        icons::mark(
            ui,
            place,
            "plugin-target",
            if lit { C::WHITE } else { LABEL },
        );
        if press.clicked() {
            wish = Some(Wish::Target);
        }
        // One of others has the choice of its window there.
        let own = insert.foreign.is_some();
        let x = if own { 132. } else { 0. };
        let keyed = self.s.is_some_and(|s| s.keyed) || self.key.is_some();
        if keyed || own && insert.key.is_some() {
            text(
                ui,
                all.min + vec2(9. + x, 71.),
                Align2::LEFT_CENTER,
                10.,
                LABEL,
                "Key",
            );
            let key = insert.key.as_deref().unwrap_or("no key input");
            let lit = insert.key.is_some();
            let press = tracks::field(ui, at(63., 35. + x, 17., 95.), "Key Input", key, lit);
            let press = match &self.key {
                Some(name) => press.on_hover_text(name),
                None => press,
            };
            window::choices(&press, |ui| {
                if ui.selectable_label(!lit, "no key input").clicked() {
                    wish = Some(Wish::Chain(Change::Key(slot, None)));
                }
                let others = self.doc.rows().map(|n| &self.doc.tracks[n]);
                // Nobody can listen to a Master Fader, only to what it is for.
                let others = others.filter(|t| t.name != track.name && !t.is_master());
                for t in others {
                    let now = insert.key.as_ref() == Some(&t.name);
                    if ui.selectable_label(now, &t.name).clicked() {
                        wish = Some(Wish::Chain(Change::Key(slot, Some(t.name.clone()))));
                    }
                }
            });
        }
        if let Some(c) = &insert.compatibility
            && self.s.is_some()
        {
            let place = Rect::from_min_max(all.min + vec2(141., 63.), all.max - vec2(8., 4.));
            tracks::fitted(ui, place, 10., LABEL, &format!("in place of {}", c.name));
        }
        wish
    }
    /// The settings menu, the librarian and the buttons below it.
    fn settings(&mut self, ui: &mut egui::Ui, all: Rect, insert: &Insert) -> Option<Wish> {
        let at = |top: f32, left: f32, high: f32, wide: f32| {
            Rect::from_min_size(all.min + vec2(left, top), vec2(wide, high))
        };
        let (s, origin) = (self.s?, self.origin?);
        let mut wish = None;
        let preset = &origin.preset;
        let press = key(
            ui,
            at(3., 240., 12., 12.),
            Key::new("Settings Menu", "Plug-In Settings menu"),
        );
        icons::mark(ui, at(3., 240., 12., 12.), "dropdown-small", C::WHITE);
        window::choices(&press, |ui| {
            let filed = origin.file().is_some();
            let mut item = |ui: &mut egui::Ui, on: bool, name: &str, keys: &str, asked: Wish| {
                let button = egui::Button::new(name).shortcut_text(keys);
                if ui.add_enabled(on, button).clicked() {
                    wish = Some(asked);
                    ui.close();
                }
            };
            item(ui, true, "Save Settings", "Ctrl+Shift+S", Wish::Save);
            item(ui, true, "Save Settings As…", "", Wish::SaveAs);
            item(ui, true, "Copy Settings", "Ctrl+Shift+C", Wish::Copy);
            let copied = self.shelf.copied(s).is_some();
            item(ui, copied, "Paste Settings", "Ctrl+Shift+V", Wish::Paste);
            item(ui, true, "Import Settings…", "", Wish::Import);
            let free = filed && !preset.locked;
            item(ui, free, "Delete Current Settings File…", "", Wish::Delete);
            let name = match preset.locked {
                true => "Unlock Settings File",
                false => "Lock Settings File",
            };
            item(ui, filed, name, "", Wish::Lock(!preset.locked));
            ui.separator();
            item(ui, true, "Set As User Default", "", Wish::SetDefault);
            ui.menu_button("Settings Preferences", |ui| {
                ui.menu_button("Set Plug-In Default To", |ui| {
                    let own = self.shelf.uses_own(s.id);
                    let mut now = own == Some(true);
                    if skin::radio_value(ui, &mut now, false, "Factory Default").clicked() {
                        wish = Some(Wish::UseDefault(false));
                    }
                    let user = skin::Radio::new(now, "User Default");
                    if ui.add_enabled(own.is_some(), user).clicked() {
                        wish = Some(Wish::UseDefault(true));
                    }
                });
                ui.menu_button("Save Plug-In Settings To", |ui| {
                    for (name, there) in [("Session Folder", true), ("Root Settings Folder", false)]
                    {
                        if skin::radio(ui, self.shelf.in_session == there, name).clicked() {
                            wish = Some(Wish::InSession(there));
                        }
                    }
                });
                if ui.button("Set Root Settings Folder…").clicked() {
                    wish = Some(Wish::Root);
                    ui.close();
                }
            });
        });
        let edited = origin.edited(&insert.params, insert.sequence.as_deref());
        // An asterisk, since the interface font has no italics to show an edit.
        let shown = match edited {
            true => format!("{} *", preset.name),
            false => preset.name.clone(),
        };
        let press = tracks::field(ui, at(20., 140., 17., 112.), "Librarian", &shown, true);
        if press.clicked() {
            self.shelf.look_again();
        }
        window::choices(&press, |ui| {
            let list = self.shelf.list(s, self.session);
            let mut folder = "";
            for (n, p) in list.iter().enumerate() {
                if p.folder != folder {
                    folder = &p.folder;
                    ui.separator();
                    ui.label(RichText::new(folder).size(10.).color(LABEL));
                }
                let row = ui.push_id(n, |ui| ui.selectable_label(p.same(preset), &p.name));
                if row.inner.clicked() {
                    wish = Some(Wish::Take(p.clone()));
                }
            }
        });
        for (x, name, word, by) in [
            (140., "Previous Setting", "−", -1),
            (156., "Next Setting", "+", 1),
        ] {
            if plate(ui, at(38., x, 17., 16.), Key::new(name, name), word).clicked() {
                self.shelf.look_again();
                wish = Some(Wish::Step(by));
            }
        }
        let lit = self.rack.browser.is_some();
        let face = Key::new("Settings Select", "List the settings").lit(lit, PICKED);
        if plate(ui, at(38., 172., 17., 17.), face, "…").clicked() {
            wish = Some(Wish::Browse);
        }
        let face = Key::new(
            "Compare",
            "Switch between the saved and the edited settings",
        );
        let face = face.lit(edited, PICKED);
        let face = face.enabled(origin.comparable(&insert.params, insert.sequence.as_deref()));
        if plate(ui, at(38., 191., 17., 60.), face, "Compare").clicked() {
            wish = Some(Wish::Compare);
        }
        wish
    }
    /// A question over the window. It holds back everything below.
    fn question(&mut self, ui: &mut egui::Ui, wish: Option<Wish>) -> Option<Wish> {
        let Some(asked) = &mut self.rack.question else {
            return wish;
        };
        let (mut ok, mut done) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        let id = ui.id().with("question");
        let shown = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(300.);
            ui.spacing_mut().item_spacing.y = 6.;
            let mut none = String::new();
            let (name, error) = match asked {
                Question::Automation(draft) => {
                    draft.show(ui);
                    ("OK", &mut draft.error)
                }
                Question::Stale(stale) => {
                    ui.label(stale.asks());
                    ("Go On", &mut none)
                }
                Question::Name { typed, error } => {
                    ui.label("Name of the settings:");
                    let edit = egui::TextEdit::singleline(typed).desired_width(290.);
                    let edit = ui.add(edit);
                    if ui.memory(|m| m.focused().is_none()) && !ok {
                        edit.request_focus();
                    }
                    ("Save", error)
                }
                Question::Erase { name, error } => {
                    ui.label(format!("Delete the file “{name}” for good?"));
                    ("Delete", error)
                }
                Question::Delete { preset, error } => {
                    let name = &preset.name;
                    ui.label(format!("Delete the file “{name}” for good?"));
                    ("Delete", error)
                }
            };
            if !error.is_empty() {
                ui.colored_label(RED, &**error);
            }
            dialogs::buttons(ui, name, &mut ok, &mut done);
            match asked {
                Question::Automation(_) => Wish::ApplyAutomation,
                Question::Name { .. } => Wish::SaveAs,
                Question::Stale(_) => Wish::Hosted(host_presets::Ask::GoOn),
                Question::Erase { .. } => Wish::Hosted(host_presets::Ask::Delete),
                Question::Delete { .. } => Wish::Delete,
            }
        });
        if done {
            self.rack.question = None;
            return None;
        }
        ok.then_some(shown.inner)
    }
    /// Settings keys go to the plug-in in the window that has the keyboard.
    fn keys(&self, ui: &egui::Ui) -> Option<Wish> {
        self.s?;
        // Windows inside the main one share its keys, which are for the session.
        if ui.ctx().embed_viewports()
            || !ui.is_enabled()
            || self.rack.question.is_some()
            || ui.ctx().wants_keyboard_input()
        {
            return None;
        }
        // The system turns these into requests for the clipboard.
        let (copy, paste, save) = ui.input(|i| {
            let held = i.modifiers.command && i.modifiers.shift;
            let any = |f: fn(&egui::Event) -> bool| held && i.events.iter().any(f);
            (
                any(|e| matches!(e, egui::Event::Copy)),
                any(|e| matches!(e, egui::Event::Paste(_))),
                window::struck(i, egui::Key::S).is_some_and(|m| m.command && m.shift),
            )
        });
        if copy {
            // A paste only arrives while the clipboard holds something.
            ui.ctx().copy_text("Bro Tools plug-in settings".to_owned());
        }
        match (copy, paste, save) {
            (true, ..) => Some(Wish::Copy),
            (_, true, _) => Some(Wish::Paste),
            (.., true) => Some(Wish::Save),
            _ => None,
        }
    }
    /// The Plug-In Settings window, which can walk through the list by itself.
    fn browse(
        &mut self,
        ctx: &egui::Context,
        free: bool,
        busy: bool,
    ) -> (Option<Wish>, Option<Action>) {
        let (Some(s), Some(origin), Some(mut browser)) =
            (self.s, self.origin, self.rack.browser.clone())
        else {
            return (None, None);
        };
        let preset = &origin.preset;
        let mut timed = false;
        let title = format!("Plug-In Settings · {}", s.name);
        let shell = window::Shell {
            id: egui::Id::new("plug-in settings").with(self.rack.id),
            title: &title,
            size: vec2(300., 330.),
            least: vec2(300., 220.),
        };
        let mut folders = Vec::new();
        for p in self.shelf.list(s, self.session) {
            if !p.folder.is_empty() && !folders.contains(&p.folder) {
                folders.push(p.folder.clone());
            }
        }
        // A folder can disappear with its last file.
        browser.folder = browser.folder.filter(|f| folders.contains(f));
        let mut list = self.shelf.list(s, self.session).to_vec();
        if let Some(folder) = &browser.folder {
            list.retain(|p| p.folder == *folder);
        }
        let now = list.iter().position(|p| p.same(preset));
        let mut chosen = None;
        let mut done = false;
        let (stays, key) = window::show(ctx, &shell, |ui| {
            let turn = ui.input(|i| {
                let hit = |key| window::struck(i, key).is_some_and(|m| m.command);
                i32::from(hit(egui::Key::ArrowDown)) - i32::from(hit(egui::Key::ArrowUp))
            });
            // Windows inside the main one all see the same keys.
            let alone = free && !ui.ctx().embed_viewports();
            if alone && turn != 0 {
                // All folders together come first.
                let at = browser.folder.as_ref();
                let at = at.and_then(|f| folders.iter().position(|o| o == f));
                let at = at.map_or(0, |n| n as i32 + 1) + turn;
                let at = at.clamp(0, folders.len() as i32) as usize;
                browser.folder = at.checked_sub(1).map(|n| folders[n].clone());
            }
            let frame = egui::Frame::NONE.inner_margin(8);
            frame.show(ui, |ui| {
                ui.add_enabled_ui(free, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Folder:");
                        let shown = browser.folder.as_deref().unwrap_or("All");
                        egui::ComboBox::from_id_salt("folder")
                            .width(220.)
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut browser.folder, None, "All");
                                for f in &folders {
                                    ui.selectable_value(&mut browser.folder, Some(f.clone()), f);
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Patch:");
                        ui.add(egui::Label::new(&preset.name).truncate());
                    });
                    ui.separator();
                    let (up, down) = ui.input(|i| {
                        let hit = |key| window::struck(i, key).is_some_and(|m| m.is_none());
                        (hit(egui::Key::ArrowUp), hit(egui::Key::ArrowDown))
                    });
                    let moved = alone && (up || down) && !ui.ctx().wants_keyboard_input();
                    if moved && !list.is_empty() {
                        let last = list.len() - 1;
                        chosen = Some(match now {
                            Some(n) if up => n.saturating_sub(1),
                            Some(n) => (n + 1).min(last),
                            None => 0,
                        });
                    }
                    let room = (ui.available_height() - 62.).max(60.);
                    egui::ScrollArea::vertical()
                        .max_height(room)
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            for (n, p) in list.iter().enumerate() {
                                let row = egui::Button::selectable(now == Some(n), &p.name);
                                let row = row.truncate();
                                let row = ui.push_id(n, |ui| {
                                    ui.add_sized([ui.available_width(), 18.], row)
                                });
                                if row.inner.clicked() {
                                    chosen = Some(n);
                                }
                                if chosen == Some(n) {
                                    row.inner.scroll_to_me(None);
                                }
                            }
                        });
                    ui.separator();
                    ui.horizontal(|ui| {
                        let time = ui.input(|i| i.time);
                        if ui
                            .checkbox(&mut browser.step, "Increment Setting Every")
                            .changed()
                        {
                            browser.since = time;
                        }
                        ui.add(
                            egui::DragValue::new(&mut browser.seconds)
                                .range(1.0..=60.)
                                .speed(0.1)
                                .fixed_decimals(0),
                        );
                        ui.label("Sec");
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| done |= ui.button("Done").clicked());
                    });
                });
                let time = ui.input(|i| i.time);
                if chosen.is_some() || !free {
                    browser.since = time;
                } else if browser.step && !list.is_empty() {
                    let left = f64::from(browser.seconds) - (time - browser.since);
                    if left <= 0. && busy {
                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    } else if left <= 0. {
                        timed = true;
                        browser.since = time;
                        chosen = Some(now.map_or(0, |n| (n + 1) % list.len()));
                    } else {
                        let wait = Duration::from_secs_f64(left.min(1.));
                        ui.ctx().request_repaint_after(wait);
                    }
                }
            });
        });
        self.rack.browser = (stays && !done).then_some(browser);
        if !stays || done {
            chosen = None;
        }
        let preset = chosen.and_then(|n| list.get(n).cloned());
        let wish = match timed {
            true => preset.map(Wish::Hear),
            false => preset.map(Wish::Take),
        };
        (wish, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn every_processor_has_artwork() {
        for s in CATALOG {
            assert!(icons::panel_bytes(s.family).is_some(), "{}", s.id);
        }
    }
    #[test]
    fn paused_chain_edits_keep_one_live_input_and_do_not_follow() -> Result<()> {
        use super::super::hear::tests::Room;
        let mut room = Room::new()?;
        room.press(1, arm::Press::Record);
        room.play()?;
        room.step(4);
        room.studio.run(Action::Pause)?;
        room.step(12);
        room.studio.change_chain(0, Change::Add("trim"))?;
        assert!(room.studio.playback.is_none());
        for _ in 0..8 {
            assert!(room.step(1).iter().all(|x| (*x - 0.1).abs() < 1e-5));
        }
        let doc = room.studio.doc.as_mut().unwrap();
        assert!(Studio::native_chain(doc));
        doc.tracks[0].inserts[0].hardware = Some("Desk".into());
        assert!(!Studio::native_chain(doc));
        Ok(())
    }
    #[test]
    fn lookahead_inserts_keep_the_audible_place_when_added_and_removed() -> Result<()> {
        use super::super::hear::tests::Room;
        let mut room = Room::new()?;
        room.play()?;
        room.step(8);
        let heard = |room: &Room| room.studio.playback.as_ref().unwrap().ctrl.reached();
        let start = heard(&room);
        room.studio.change_chain(0, Change::Add("limiter"))?;
        let block = room.step(8).len() as u64 / 2;
        assert!(heard(&room) > start + 8 * block);
        room.studio.change_chain(0, Change::Remove(0))?;
        room.step(8);
        assert_eq!(heard(&room), start + 16 * block);
        Ok(())
    }
    #[test]
    fn a_running_native_chain_keeps_its_place_and_audio() -> Result<()> {
        use super::super::hear::tests::Room;
        let mut room = Room::new()?;
        let mut reference = Room::new()?;
        room.play()?;
        reference.play()?;
        room.step(4);
        reference.step(4);
        let heard = |room: &Room| room.studio.playback.as_ref().unwrap().ctrl.reached();
        for change in [
            Change::Add("trim"),
            Change::Add("eq7"),
            Change::Swap(0, 1),
            Change::Replace(0, "trim"),
            Change::Remove(1),
        ] {
            let at = heard(&room);
            assert!(room.studio.change_chain(0, change)?);
            let moved = room.step(1);
            let plain = reference.step(1);
            assert_eq!(heard(&room), at + (moved.len() / 2) as u64);
            if room.studio.doc.as_ref().unwrap().tracks[0].inserts.len() == 1 {
                assert!(moved.iter().zip(plain).all(|(a, b)| (a - b).abs() < 1e-5));
            }
            room.step(3);
            reference.step(3);
        }
        Ok(())
    }
    #[test]
    fn chain_changes_undo_and_refuse_bad_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.brotools");
        let wav = dir.path().join("tone.wav");
        let mut w = hound::WavWriter::create(
            &wav,
            hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )?;
        for n in 0..480i16 {
            w.write_sample(n)?;
        }
        w.finalize()?;
        let doc = Session::stems(&path, &[wav])?;
        let mut app = Studio::default();
        app.refresh(doc.clone(), path, MediaPool::default())?;
        app.change_chain(0, Change::Add("eq7"))?;
        app.change_chain(0, Change::Add("comp"))?;
        app.change_chain(0, Change::Swap(1, 0))?;
        let ids = |app: &Studio| {
            let list = &app.doc.as_ref().unwrap().tracks[0].inserts;
            list.iter().map(|i| i.plugin.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&app), ["comp", "eq7"]);
        let gone = Change::Key(0, Some("Missing".into()));
        assert!(app.change_chain(0, gone).is_err());
        assert_eq!(ids(&app), ["comp", "eq7"]);
        for _ in 0..3 {
            app.run(Action::Undo(false))?;
        }
        assert_eq!(app.doc.as_ref(), Some(&doc));
        app.run(Action::Undo(true))?;
        assert_eq!(ids(&app), ["eq7"]);
        Ok(())
    }
    #[test]
    fn windows_follow_their_tracks_and_close_with_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let track = |name: &str| brotools_engine::Track::auxiliary(name.into());
        let session = |names: &[&str]| Session {
            grouping: Default::default(),
            timecode: Default::default(),
            pan_depth: Default::default(),
            bit_depth: Default::default(),
            song: None,
            split_stereo: false,
            bar_offset: 0,
            container: Default::default(),
            outputs: vec![],
            loose: vec![],
            video: None,
            version: 1,
            sample_rate: 48_000,
            locations: vec![],
            minimum_frames: Some(100),
            tracks: names.iter().map(|n| track(n)).collect(),
        };
        let mut app = Studio::default();
        let path = dir.path().join("a.brotools");
        let load = |app: &mut Studio, names: &[&str], path: &Path| {
            app.refresh(session(names), path.into(), MediaPool::default())
        };
        let open = |app: &Studio| app.rack.open.iter().map(|r| r.track).collect::<Vec<_>>();
        load(&mut app, &["A", "B", "C"], &path)?;
        app.open_rack_at(1, 0);
        load(&mut app, &["A", "New", "B", "C"], &path)?;
        assert_eq!(open(&app), [2]);
        load(&mut app, &["B", "C"], &path)?;
        assert_eq!(open(&app), [0]);
        load(&mut app, &["C"], &path)?;
        assert!(open(&app).is_empty() && app.rack.target.is_none());
        app.open_rack_at(0, 0);
        load(&mut app, &["C"], &dir.path().join("b.brotools"))?;
        assert!(open(&app).is_empty());
        Ok(())
    }

    struct Desk {
        ctx: egui::Context,
        studio: Studio,
        time: f64,
        /// Nothing else holds the session.
        free: bool,
        dir: tempfile::TempDir,
    }
    impl Desk {
        fn new(plugins: &[&str]) -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let mut studio = Studio::default();
            studio.rack.shelf = Shelf::at(dir.path());
            let mut tracks = ["Vox", "Drums"].map(|n| {
                let mut t = brotools_engine::Track::auxiliary(n.into());
                t.routing.auxiliary = false;
                t
            });
            tracks[0].inserts = plugins.iter().map(|id| Insert::new(id)).collect();
            let doc = Session {
                version: 1,
                sample_rate: 48_000,
                locations: vec![],
                minimum_frames: Some(100),
                tracks: tracks.into(),
                grouping: Default::default(),
                timecode: Default::default(),
                pan_depth: Default::default(),
                bit_depth: Default::default(),
                song: None,
                split_stereo: false,
                bar_offset: 0,
                container: Default::default(),
                outputs: vec![],
                loose: vec![],
                video: None,
            };
            let path = dir.path().join("Song").join("Song.brotools");
            studio.refresh(doc, path, MediaPool::default())?;
            studio.open_rack_at(0, 0);
            Ok(Self {
                ctx: egui::Context::default(),
                studio,
                time: 0.,
                free: true,
                dir,
            })
        }
        fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.time += 0.1;
            let modifiers = events.iter().rev().find_map(|e| match e {
                egui::Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            });
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1300., 1000.))),
                time: Some(self.time),
                modifiers: modifiers.unwrap_or_default(),
                events,
                ..Default::default()
            };
            let (studio, free) = (&mut self.studio, self.free);
            self.ctx.run(input, |ctx| {
                studio.plugin_windows(ctx, free);
                if !studio.holding() {
                    studio.commit_pending_mix();
                }
            })
        }
        /// Every line of text on screen and its place, from bottom to top.
        fn texts(&mut self) -> Vec<(String, Rect, Rect)> {
            self.frame(vec![]);
            let out = self.frame(vec![]);
            let all = out.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.visual_bounding_rect(),
                    s.clip_rect,
                )),
                _ => None,
            });
            all.collect()
        }
        fn find(&mut self, words: &str) -> egui::Pos2 {
            let texts = self.texts();
            let last = texts.iter().rev().find(|t| t.0 == words);
            let shown = || texts.iter().map(|t| &t.0).collect::<Vec<_>>();
            last.unwrap_or_else(|| panic!("no {words} in {:?}", shown()))
                .1
                .center()
        }
        fn press(&mut self, pos: egui::Pos2, pressed: bool) {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
        fn click(&mut self, words: &str) {
            let pos = self.find(words);
            self.click_at(pos);
        }
        fn click_at(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.press(pos, true);
            self.press(pos, false);
        }
        /// Rest on an entry until its submenu opens.
        fn hover(&mut self, words: &str) {
            let pos = self.find(words);
            self.click_at(pos);
        }
        fn drag(&mut self, from: egui::Pos2, by: egui::Vec2) {
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.press(from, true);
            for n in 1..=4 {
                self.frame(vec![egui::Event::PointerMoved(from + by * n as f32 / 4.)]);
            }
            self.press(from + by, false);
            self.frame(vec![]);
        }
        fn key(&mut self, key: egui::Key) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        fn insert(&self) -> &Insert {
            &self.studio.doc.as_ref().unwrap().tracks[0].inserts[0]
        }
    }

    #[test]
    fn a_knob_is_one_undo_step_and_compare_brings_it_back() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let label = desk.find("Threshold");
        desk.drag(label + vec2(0., 28.), vec2(0., -40.));
        let moved = desk.insert().params["threshold"];
        assert!(moved > -20., "{moved}");
        assert_eq!(desk.studio.history.done(), 1);
        desk.click("Compare");
        assert!(desk.insert().params.is_empty());
        desk.click("Compare");
        assert_eq!(desk.insert().params["threshold"], moved);
        desk.click("Bypass");
        assert!(desk.insert().bypass);
        // Compare twice and the bypass are steps of their own.
        for _ in 0..4 {
            desk.studio.run(Action::Undo(false))?;
        }
        assert_eq!(*desk.insert(), Insert::new("comp"));
        let gesture = |desk: &mut Desk, pos: egui::Pos2, enable: bool| {
            let mods = egui::Modifiers::COMMAND | egui::Modifiers::MAC_CMD | start::START;
            desk.frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                desk.frame(vec![egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: if enable {
                        mods | egui::Modifiers::ALT
                    } else {
                        mods
                    },
                }]);
            }
        };
        for name in ["Threshold", "Bypass"] {
            let offset = if name == "Threshold" { 28. } else { 0. };
            let pos = desk.find(name) + vec2(0., offset);
            gesture(&mut desk, pos, true);
            assert!(desk.insert().params.is_empty() && !desk.insert().bypass);
            let (what, ..) =
                riding::plugs::choices(&desk.studio.doc.as_ref().unwrap().tracks[0], 0)
                    .into_iter()
                    .find(|c| c.1 == name && c.2)
                    .ok_or("not enabled")?;
            gesture(&mut desk, pos, false);
            assert_eq!(desk.studio.auto_lanes.view(0), Some(what));
        }
        let auto = desk.find("Auto");
        gesture(&mut desk, auto, true);
        let enabled = riding::plugs::choices(&desk.studio.doc.as_ref().unwrap().tracks[0], 0);
        assert!(enabled.len() > 2 && enabled.iter().all(|c| c.2));
        let mut desk = Desk::new(&["comp", "trim"])?;
        for accept in [false, true] {
            desk.click("Auto");
            desk.click("Plug-In Automation…");
            desk.click("Add All");
            desk.click("Insert B");
            desk.click("Add All");
            assert!(desk.insert().moves.is_empty());
            desk.click(if accept { "OK" } else { "Cancel" });
            let track = &desk.studio.doc.as_ref().unwrap().tracks[0];
            assert!(track.inserts.iter().all(|i| i.moves.is_empty() != accept));
        }
        assert_eq!(desk.studio.history.done(), 1);
        desk.studio.run(Action::Undo(false))?;
        assert!(
            desk.studio.doc.as_ref().unwrap().tracks[0]
                .inserts
                .iter()
                .all(|i| i.moves.is_empty())
        );
        Ok(())
    }
    #[test]
    fn controls_that_change_the_latency_move_their_group_too() -> Result<()> {
        use brotools_engine::{Attribute, Group};
        let mut desk = Desk::new(&["gate"])?;
        desk.studio.rework("", |d, _, _| {
            let other = d.duplicate_tracks(&[0].into(), &Default::default())?;
            let mut group = Group::new(1, "G");
            group.attributes = Some([Attribute::Plugin(0)].into());
            let members = other.iter().copied().chain([0]).collect();
            d.put_group(group, &members, None, true)?;
            Ok(other)
        })?;
        let ahead = spec("gate").unwrap().params.iter();
        let ahead = ahead.clone().find(|p| p.id == "look_ahead").unwrap();
        let steps = desk.studio.history.done();
        let both = |desk: &Desk| {
            let doc = desk.studio.doc.as_ref().unwrap();
            let own = doc.tracks.iter().filter(|t| !t.inserts.is_empty());
            own.map(|t| t.inserts[0].params.clone()).collect::<Vec<_>>()
        };
        desk.studio
            .change_chain(0, Change::Structural(0, ahead, 1.))?;
        assert_eq!(both(&desk).len(), 2);
        assert!(both(&desk).iter().all(|p| p["look_ahead"] == 1.));
        let params = Params::from([("threshold".into(), -30.)]);
        desk.studio
            .change_chain(0, Change::Settings(0, params.clone(), None))?;
        assert_eq!(both(&desk), [params.clone(), params]);
        assert_eq!(desk.studio.history.done(), steps + 2);
        Ok(())
    }
    #[test]
    fn figures_can_be_typed() -> Result<()> {
        let mut desk = Desk::new(&["eq1"])?;
        desk.click("1 kHz");
        desk.frame(vec![egui::Event::Text("8k".into())]);
        desk.key(egui::Key::Enter);
        desk.frame(vec![]);
        assert_eq!(desk.insert().params["freq"], 8_000.);
        Ok(())
    }
    #[test]
    fn tuner_locks_to_a_note_and_loads_alternate_tunings() -> Result<()> {
        let mut desk = Desk::new(&["tuner"])?;
        desk.click("F#4");
        assert_eq!(desk.insert().params["target"], 66.);
        assert_eq!(desk.insert().params["auto"], 0.);
        desk.click("Strobe");
        assert_eq!(desk.insert().params["mode"], 1.);
        desk.click("…");
        desk.click("Guitar Drop D");
        desk.click("Done");
        assert_eq!(desk.insert().params["chrm"], 0.);
        assert_eq!(desk.insert().params["in01"], 38.);
        desk.click("B3");
        assert_eq!(desk.insert().params["target"], 59.);
        Ok(())
    }
    #[test]
    fn settings_are_saved_listed_and_taken_up() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let ratio = desk.find("Ratio") + vec2(0., 28.);
        desk.drag(ratio, vec2(30., 0.));
        let mine = desk.insert().params.clone();
        let menu = desk.find("Compare") + vec2(25., -40.);
        desk.click_at(menu);
        desk.click("Save Settings As…");
        desk.frame(vec![]);
        desk.frame(vec![egui::Event::Text("Mine".into())]);
        desk.click("Save");
        let file = desk.dir.path().join("Settings/comp/Mine.bropreset");
        assert!(file.is_file());
        // The buttons go round: the factory default, then the file.
        desk.click("+");
        assert!(desk.insert().params.is_empty());
        desk.click("−");
        assert_eq!(desk.insert().params, mine);
        desk.click("…");
        desk.click(presets::FACTORY);
        assert!(desk.insert().params.is_empty());
        desk.click("Done");
        desk.click("−");
        desk.click_at(menu);
        desk.click("Delete Current Settings File…");
        assert!(file.is_file());
        desk.click("Delete");
        assert!(!file.exists());
        assert_eq!(desk.insert().params, mine);
        Ok(())
    }
    #[test]
    fn guitar_window_follows_the_selected_track_and_opens_real_slots() -> Result<()> {
        let mut desk = Desk::new(&["eq7", "tuner", "drive", "amp"])?;
        desk.studio.rack.clear();
        desk.studio.rack.guitar = true;
        desk.studio.paste_target = Some(0);
        let shown = desk.texts();
        for name in ["Chromatic Tuner", "Bro Drive", "Bro Amp"] {
            assert!(shown.iter().any(|t| t.0 == name), "{name}");
        }
        assert!(!shown.iter().any(|t| t.0 == spec("eq7").unwrap().name));
        desk.free = false;
        desk.click("Bro Amp");
        assert!(desk.studio.rack.open.is_empty());
        desk.free = true;
        desk.click("Bro Amp");
        assert!(desk.studio.rack_at(0, 3).is_some());
        desk.studio.rack.open.clear();
        desk.studio.paste_target = Some(1);
        let shown = desk.texts();
        assert!(shown.iter().any(|t| t.0 == "Drums"));
        assert!(!shown.iter().any(|t| t.0 == "Bro Amp"));
        desk.studio.rack.clear();
        assert!(!desk.studio.rack.guitar);
        Ok(())
    }
    #[test]
    fn the_header_changes_track_place_plug_in_and_key() -> Result<()> {
        let mut desk = Desk::new(&["comp", "eq7"])?;
        desk.click("no key input");
        desk.click("Drums");
        assert_eq!(desk.insert().key.as_deref(), Some("Drums"));
        desk.click("A");
        desk.click("B   Bro EQ 7");
        desk.find("LOW MID");
        desk.click("Bro EQ 7");
        desk.hover("Dynamics");
        desk.click("Bro Gate");
        let ids = |desk: &Desk| {
            let list = desk.studio.doc.as_ref().unwrap().tracks[0].inserts.iter();
            list.map(|i| i.plugin.clone()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&desk), ["comp", "gate"]);
        // This control changes the latency, so the session is prepared again.
        let look = desk.find("Look ahead") + vec2(0., 28.);
        desk.click_at(look);
        let doc = desk.studio.doc.as_ref().unwrap();
        assert_eq!(doc.tracks[0].inserts[1].params["look_ahead"], 1.);
        desk.click("Vox");
        desk.click("Drums");
        desk.find("Choose a plug-in in the header above.");
        desk.click("no insert");
        desk.hover("Reverb");
        desk.click("Bro Verb");
        let doc = desk.studio.doc.as_ref().unwrap();
        assert_eq!(doc.tracks[1].inserts[0].plugin, "verb");
        desk.click("Bro Verb");
        desk.click("no insert");
        assert!(desk.studio.rack.open.is_empty());
        Ok(())
    }
    #[test]
    fn an_untargeted_window_stays_when_another_opens() -> Result<()> {
        let mut desk = Desk::new(&["comp", "eq7"])?;
        desk.studio.open_rack_at(0, 1);
        assert_eq!(desk.studio.rack.open.len(), 1);
        // It has a picture and no words, and is the last button of its size.
        desk.find("Bypass");
        let target = desk.ctx.viewport(|v| {
            let rects = v.prev_pass.widgets.layers().flat_map(|(_, all)| all);
            let same = rects.filter(|r| (r.rect.size() - vec2(17., 17.)).length() < 0.1);
            let places = same.map(|r| r.rect.center());
            places.max_by(|a, b| a.x.total_cmp(&b.x)).expect("Target")
        });
        desk.click_at(target);
        desk.studio.open_rack_at(0, 0);
        assert_eq!(desk.studio.rack.open.len(), 2);
        desk.frame(vec![]);
        assert_eq!(desk.studio.rack.open.len(), 2);
        // Shift-click adds a window and leaves the target alone.
        let target = desk.studio.rack.target;
        desk.studio.answer(1, tracks::Ask::Another(0));
        desk.studio.answer(1, tracks::Ask::Another(0));
        assert_eq!(desk.studio.rack.open.len(), 3);
        assert_eq!(desk.studio.rack.target, target);
        Ok(())
    }
    #[test]
    fn windows_still_follow_after_the_undo_of_a_color() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let app = &mut desk.studio;
        let color = edits::Command::Color(edits::Paint::Tracks, Some([1, 2, 3]));
        app.pick(0);
        app.run(Action::Command(color))?;
        app.run(Action::Undo(false))?;
        assert!(app.rack.plan.is_none());
        let mut next = app.doc.clone().unwrap();
        let first = brotools_engine::Track::auxiliary("First".into());
        next.tracks.insert(0, first);
        let (path, pool) = (app.path.clone(), app.pool.clone());
        app.refresh(next, path, pool)?;
        assert_eq!(app.rack.open[0].track, 1);
        Ok(())
    }
    #[test]
    fn a_plug_in_is_made_safe_in_its_window() -> Result<()> {
        let mut desk = Desk::new(&["comp", "comp"])?;
        let safe = |desk: &Desk| {
            let own = desk.studio.doc.as_ref().unwrap().tracks[0].inserts.iter();
            own.map(|i| i.safe).collect::<Vec<_>>()
        };
        desk.click("Safe");
        assert_eq!(safe(&desk), [true, false]);
        // Other changes leave it, and it goes where its plug-in goes.
        desk.click("Bypass");
        assert_eq!(safe(&desk), [true, false]);
        desk.studio.change_chain(0, Change::Swap(0, 1))?;
        assert_eq!(safe(&desk), [false, true]);
        for _ in 0..3 {
            desk.studio.run(Action::Undo(false))?;
        }
        assert_eq!(safe(&desk), [false, false]);
        Ok(())
    }
    #[test]
    fn windows_and_settings_follow_their_inserts() -> Result<()> {
        let mut desk = Desk::new(&["comp", "comp"])?;
        let ratio = |r: f32| Params::from([("ratio".into(), r)]);
        let s = spec("comp").unwrap();
        let app = &mut desk.studio;
        let kept = app.rack.shelf.save_as(s, "Mine", &ratio(5.), None)?;
        let file = kept.path.clone().unwrap();
        app.rack.beside(0, 1);
        desk.frame(vec![]);
        let app = &mut desk.studio;
        let mut rack = app.rack.open[1].clone();
        let origin = Shelf::start("comp", kept.clone());
        app.grant(&mut rack, Wish::Take(kept), Some(origin), None)?;
        app.rack.open[1].browser = Some(Browser {
            folder: None,
            step: false,
            seconds: 5.,
            since: 0.,
        });
        // The first one moves later, and the second makes room.
        app.change_chain(0, Change::Swap(0, 1))?;
        let places = |app: &Studio| app.rack.open.iter().map(|r| r.slot).collect::<Vec<_>>();
        assert_eq!(places(app), [1, 0]);
        let origin = |app: &mut Studio, slot: usize| {
            let insert = app.doc.as_ref().unwrap().tracks[0].inserts[slot].clone();
            app.rack.shelf.origin((0, slot), &insert, None).preset
        };
        assert_eq!(origin(app, 0).path.as_ref(), Some(&file));
        app.run(Action::Undo(false))?;
        assert_eq!(places(app), [0, 1]);
        assert_eq!(origin(app, 1).path.as_ref(), Some(&file));
        // Another plug-in and a fresh one do not inherit the file.
        app.change_chain(0, Change::Replace(1, "eq7"))?;
        assert!(app.rack.open[1].browser.is_none());
        app.change_chain(0, Change::Replace(1, "comp"))?;
        assert!(origin(app, 1).path.is_none());
        // Nor do the settings from before the file was loaded.
        for _ in 0..3 {
            app.run(Action::Undo(false))?;
        }
        assert!(origin(app, 1).path.is_none());
        app.change_chain(0, Change::Remove(0))?;
        assert_eq!(places(app), [0]);
        // Turning to a place that has a window takes that window's place.
        app.change_chain(0, Change::Add("gate"))?;
        app.open_rack_at(0, 1);
        desk.frame(vec![]);
        desk.click("B");
        desk.click("A   Bro Comp");
        desk.frame(vec![]);
        assert_eq!(places(&desk.studio), [0]);
        Ok(())
    }
    #[test]
    fn one_more_or_less_keeps_the_others() {
        let make = |ids: &str| {
            let all = ids.chars().map(|c| Insert::new(&c.to_string()));
            all.collect::<Vec<_>>()
        };
        let went = |a: &str, b: &str| {
            let all = moved(&make(a), &make(b)).into_iter();
            all.map(|m| match m {
                Some((n, true)) => n.to_string(),
                Some((n, false)) => format!("{n}?"),
                None => "-".into(),
            })
            .collect::<Vec<_>>()
            .join(" ")
        };
        assert_eq!(went("aab", "aa"), "0 1 -");
        assert_eq!(went("aa", "aab"), "0 1");
        assert_eq!(went("aab", "ab"), "0? - 1");
        assert_eq!(went("ab", "aab"), "0? 2");
        assert_eq!(went("abc", "bc"), "- 0 1");
        assert_eq!(went("bc", "abc"), "1 2");
        assert_eq!(went("abca", "baca"), "1 0 2 3");
        assert_eq!(went("", "a"), "");
        assert_eq!(went("a", ""), "-");
        assert_eq!(went("ab", "ac"), "0 -");
    }
    #[test]
    fn a_fresh_one_of_the_same_kind_leaves_nothing_to_the_old_one() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let app = &mut desk.studio;
        app.change_chain(0, Change::Key(0, Some("Drums".into())))?;
        app.change_chain(0, Change::Replace(0, "comp"))?;
        let s = spec("comp").unwrap();
        let kept = app.rack.shelf.save_as(s, "Plain", &Params::new(), None)?;
        app.rack.shelf.came_from((0, 0), Shelf::start("comp", kept));
        app.rack.open[0].browser = Some(Browser {
            folder: None,
            step: true,
            seconds: 5.,
            since: 0.,
        });
        // Choosing it once more is no replacement.
        let mut rack = app.rack.open[0].clone();
        app.grant(
            &mut rack,
            Wish::Chain(Change::Replace(0, "comp")),
            None,
            None,
        )?;
        assert!(rack.browser.as_ref().is_some_and(|b| b.step));
        app.run(Action::Undo(false))?;
        assert_eq!(desk.insert().key.as_deref(), Some("Drums"));
        let insert = desk.insert().clone();
        let app = &mut desk.studio;
        assert!(
            app.rack
                .shelf
                .origin((0, 0), &insert, None)
                .file()
                .is_none()
        );
        assert!(!app.rack.open[0].browser.as_ref().unwrap().step);
        Ok(())
    }
    #[test]
    fn undo_tells_equal_processors_apart() -> Result<()> {
        let mut desk = Desk::new(&["comp", "comp", "gate"])?;
        let app = &mut desk.studio;
        app.change_chain(0, Change::Key(0, Some("Drums".into())))?;
        app.rack.beside(0, 1);
        app.rack.open[1].browser = Some(Browser {
            folder: None,
            step: true,
            seconds: 5.,
            since: 0.,
        });
        app.change_chain(0, Change::Swap(0, 1))?;
        app.run(Action::Undo(false))?;
        // The key tells which one is which.
        let places = |app: &Studio| app.rack.open.iter().map(|r| r.slot).collect::<Vec<_>>();
        assert_eq!(places(app), [0, 1]);
        assert!(app.rack.open[1].browser.is_some());
        // A jump over a swap and other keys follows every step.
        let key = |name: &str| Some(name.to_owned());
        app.change_chain(0, Change::Swap(0, 1))?;
        app.change_chain(0, Change::Key(0, key("Drums")))?;
        app.change_chain(0, Change::Key(1, None))?;
        let done = app.history.done();
        app.run(Action::Recall(done - 3))?;
        assert_eq!(places(app), [0, 1]);
        // Equal ones that trade places change nothing.
        app.change_chain(0, Change::Key(0, None))?;
        let done = app.history.done();
        app.change_chain(0, Change::Swap(0, 1))?;
        assert_eq!((places(app), app.history.done()), (vec![0, 1], done));
        // Undo elsewhere leaves them alone, and undo here stops the timer.
        app.rack.open[1].browser.as_mut().unwrap().step = true;
        app.change_chain(1, Change::Add("gate"))?;
        app.run(Action::Undo(false))?;
        let steps = |app: &Studio| app.rack.open[1].browser.as_ref().map(|b| b.step);
        assert_eq!(steps(app), Some(true));
        let insert = Insert {
            bypass: false,
            params: Params::from([("ratio".into(), 9.)]),
            ..Insert::new("comp")
        };
        app.edit_insert(0, 1, insert);
        app.commit_pending_mix();
        app.run(Action::Undo(false))?;
        assert_eq!(steps(app), Some(false));
        Ok(())
    }
    #[test]
    fn a_question_names_the_file_it_deletes() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let ratio = |r: f32| Params::from([("ratio".into(), r)]);
        let s = spec("comp").unwrap();
        let app = &mut desk.studio;
        let first = app.rack.shelf.save_as(s, "A", &ratio(2.), None)?;
        let second = app.rack.shelf.save_as(s, "B", &ratio(4.), None)?;
        let mut rack = app.rack.open[0].clone();
        let origin = |p: &Preset| Some(Shelf::start("comp", p.clone()));
        app.grant(&mut rack, Wish::Delete, origin(&first), None)?;
        app.grant(&mut rack, Wish::Delete, origin(&second), None)?;
        assert!(!first.path.unwrap().exists() && second.path.unwrap().exists());
        Ok(())
    }
    #[test]
    fn listening_through_the_list_is_one_step_beside_other_moves() -> Result<()> {
        let mut desk = Desk::new(&["comp", "gate"])?;
        let s = spec("comp").unwrap();
        for (name, r) in [("A", 2.), ("B", 4.), ("C", 6.)] {
            let params = Params::from([("ratio".into(), r)]);
            desk.studio.rack.shelf.save_as(s, name, &params, None)?;
        }
        desk.studio.rack.open[0].browser = Some(Browser {
            folder: None,
            step: true,
            seconds: 1.,
            since: 0.,
        });
        for _ in 0..25 {
            desk.frame(vec![]);
        }
        assert_eq!(desk.insert().params["ratio"], 4.);
        assert_eq!(desk.studio.history.done(), 1);
        // It waits for a fader that is held in the mixer.
        let before = desk.insert().clone();
        for _ in 0..12 {
            desk.studio.rack.held = true;
            desk.studio.mix_before = desk.studio.doc.clone();
            desk.frame(vec![]);
        }
        assert_eq!(*desk.insert(), before);
        desk.studio.commit_pending_mix();
        // Another change in between ends the step.
        desk.studio.change_chain(0, Change::Swap(0, 1))?;
        desk.studio.change_chain(0, Change::Swap(0, 1))?;
        for _ in 0..5 {
            desk.frame(vec![]);
        }
        assert_eq!(desk.insert().params["ratio"], 6.);
        assert_eq!(desk.studio.history.done(), 4);
        desk.studio.run(Action::Undo(false))?;
        assert_eq!(desk.insert().params["ratio"], 4.);
        Ok(())
    }
    #[test]
    fn a_drag_is_one_step_beside_an_idle_control_surface() -> Result<()> {
        let mut desk = Desk::new(&["comp"])?;
        let from = desk.find("Threshold") + vec2(0., 28.);
        desk.frame(vec![egui::Event::PointerMoved(from)]);
        desk.press(from, true);
        for n in 1..=4 {
            let to = from - vec2(0., 10. * n as f32);
            desk.frame(vec![egui::Event::PointerMoved(to)]);
            // The main window sees no pointer and closes the step.
            desk.studio.commit_pending_mix();
        }
        desk.press(from - vec2(0., 40.), false);
        desk.frame(vec![]);
        assert_eq!(desk.studio.history.done(), 1);
        desk.drag(from, vec2(0., 20.));
        assert_eq!(desk.studio.history.done(), 2);
        desk.studio.run(Action::Undo(false))?;
        desk.studio.run(Action::Undo(false))?;
        assert!(desk.insert().params.is_empty());
        Ok(())
    }
    #[test]
    fn a_control_held_while_a_take_starts_changes_nothing() -> Result<()> {
        let mut desk = Desk::new(&["pitch"])?;
        let from = desk.find("Grain") + vec2(0., 28.);
        let up = from - vec2(0., 40.);
        for held in [true, false] {
            desk.free = true;
            desk.frame(vec![egui::Event::PointerMoved(from)]);
            desk.press(from, true);
            desk.frame(vec![egui::Event::PointerMoved(up)]);
            desk.frame(vec![]);
            desk.free = !held;
            desk.press(up, false);
            desk.frame(vec![]);
            // Without a take the same movement counts.
            let changed = !desk.insert().params.is_empty();
            assert_eq!(changed, !held);
            assert_eq!(desk.studio.history.done(), usize::from(!held));
        }
        Ok(())
    }
    #[test]
    fn a_sound_file_is_chosen_checked_and_cleared() -> Result<()> {
        let mut desk = Desk::new(&["space"])?;
        desk.find("no file");
        let folder = desk.dir.path().join("Song");
        fs::create_dir_all(&folder)?;
        let wav = |name: &str, rate: u32| -> Result<PathBuf> {
            let path = folder.join(name);
            let form = hound::WavSpec {
                channels: 1,
                sample_rate: rate,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut file = hound::WavWriter::create(&path, form)?;
            file.write_sample(9000i16)?;
            file.finalize()?;
            Ok(path)
        };
        let (hall, slow) = (wav("Hall.wav", 48_000)?, wav("Slow.wav", 44_100)?);
        let broken = folder.join("Broken.wav");
        fs::write(&broken, "not a sound")?;
        let load = |desk: &mut Desk, file: &Path| {
            let mut rack = desk.studio.rack.open[0].clone();
            desk.studio.load_sound(&mut rack, Some(file));
            desk.studio.rack.open[0] = rack;
        };
        let says = |desk: &mut Desk, words: &str| {
            let all = desk.texts();
            let all = all.iter().map(|t| t.0.as_str()).collect::<Vec<_>>();
            assert!(all.iter().any(|t| t.contains(words)), "{words}: {all:?}");
        };
        load(&mut desk, &hall);
        desk.find("Hall.wav");
        let media = |desk: &Desk| desk.insert().impulse.as_ref().map(|i| i.media.clone());
        assert_eq!(media(&desk), Some("Hall.wav".into()));
        // Files that cannot be used leave the old one.
        load(&mut desk, &slow);
        says(&mut desk, "44100 Hz");
        load(&mut desk, &broken);
        says(&mut desk, "Not loaded: this file cannot be read");
        assert_eq!(media(&desk), Some("Hall.wav".into()));
        // Choosing the one in use again is no step.
        let sum = brotools_engine::file_sha256(&hall)?;
        let kept = |desk: &Desk| desk.insert().impulse.as_ref().unwrap().sha256.clone();
        assert_eq!(kept(&desk), Some(sum.clone()));
        let done = desk.studio.history.revision();
        load(&mut desk, &hall);
        assert_eq!(desk.studio.history.revision(), done);
        // Unless it holds something else, which is told and not taken.
        let first = fs::read(&hall)?;
        let mut other = first.clone();
        *other.last_mut().unwrap() ^= 1;
        fs::write(&hall, &other)?;
        load(&mut desk, &hall);
        says(&mut desk, "Not loaded: media changed on disk");
        assert_eq!(kept(&desk), Some(sum));
        fs::write(&hall, &first)?;
        load(&mut desk, &slow);
        fs::remove_file(&hall)?;
        // A refused choice does not hide what becomes of the file in use.
        desk.studio.rack.open[0].sound.look_again();
        says(
            &mut desk,
            "This file is missing. Choose another or clear it.",
        );
        desk.click("Clear");
        assert_eq!(media(&desk), None);
        // One step back, once the file is there again.
        assert!(desk.studio.run(Action::Undo(false)).is_err());
        wav("Hall.wav", 48_000)?;
        desk.studio.run(Action::Undo(false))?;
        assert_eq!(media(&desk), Some("Hall.wav".into()));
        desk.studio.run(Action::Undo(true))?;
        desk.find("no file");
        Ok(())
    }
    #[test]
    fn nothing_in_a_plug_in_window_is_cut_off() -> Result<()> {
        for s in CATALOG {
            let high = Face::new(s).size.y;
            assert!(high <= TALLEST, "{} is {high} high", s.id);
            let mut desk = Desk::new(&[s.id])?;
            for (words, place, clip) in desk.texts() {
                let place = place.shrink(1.5);
                assert!(
                    clip.contains_rect(place) || words.is_empty(),
                    "{}: {words} at {place:?} in {clip:?}",
                    s.id
                );
            }
        }
        Ok(())
    }
}
