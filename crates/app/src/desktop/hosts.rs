//! Plug-ins of others in the open session: what opens them, the list of all that
//! were found, and the state they are asked for before the session is written.
use super::*;
use brotools_engine::{
    Watch,
    plugins::{Foreign, Insert, Use},
};
use brotools_hosting::{
    Helper, Pinned, Plugs, State,
    clap::{CLAP, format},
    scan::{self, List, Outcome, Scan, Which},
    wire::Knob,
};
use std::collections::VecDeque;
use std::sync::{
    Mutex, MutexGuard, PoisonError,
    atomic::{AtomicBool, AtomicU8, AtomicUsize},
};

/// How long the plug-ins may take to say their states before the session is saved.
pub(super) const WAIT: Duration = Duration::from_secs(2);
/// In place of the folders for plug-ins, if set. Nothing in it is no folder.
const FOLDERS: &str = "BROTOOLS_CLAP_FOLDERS";

/// What the menus offer. They reach it through the window they are in.
#[derive(Default)]
pub(super) struct Offer {
    list: Arc<List>,
    /// How many files the running scan has looked into, and of how many.
    scan: Option<[usize; 2]>,
    /// One asks for a scan of what is new, two for those that failed as well.
    wish: AtomicU8,
}
struct Search {
    worker: thread::JoinHandle<std::result::Result<List, String>>,
    seen: Arc<[AtomicUsize; 2]>,
    /// The program ends.
    stop: Arc<AtomicBool>,
}
/// A save that waits for the plug-ins. It writes the session as it was when it was asked
/// for, and whatever is edited later stays unsaved.
struct Asking {
    /// Returns the session with all that the plug-ins have said, and who did not.
    worker: thread::JoinHandle<(Session, Vec<String>)>,
    base: Session,
    path: PathBuf,
    then: Action,
    /// A script waits for the outcome. If nobody else does, it asks no questions.
    told: bool,
    quiet: bool,
}
/// The one revision that a save writes.
pub(super) struct Captured {
    /// The session when the save was asked for.
    pub base: Session,
    /// The same with what the plug-ins had to say.
    pub doc: Session,
}
/// How long the user may take to do something again that has failed.
const AGAIN: Duration = Duration::from_secs(120);
/// How long something is told that is over.
const TELLS: Duration = Duration::from_secs(20);

/// The plug-ins that did not answer, and when.
type Silent = (Vec<String>, Instant);
/// Gets the states of all plug-ins into a copy of the session, on the thread that
/// writes it. Everything that writes the open session goes through this. It keeps hold of
/// the plug-ins as they were when it was made, and has asked them by then.
#[derive(Clone, Default)]
pub(super) struct Capture {
    pins: Pinned,
    /// Which did not answer the last time, and when that was told.
    known: Arc<Mutex<Option<Silent>>>,
    /// What the window is to tell.
    notes: Arc<Mutex<Vec<String>>>,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
impl Capture {
    /// What was said last is in it even if nobody plays any more.
    pub fn fetch(&self, doc: &mut Session, stop: &dyn Fn() -> Result<()>) -> Vec<String> {
        let stop = || stop().map_err(|e| e.to_string().into());
        self.pins.fetch(doc, WAIT, &stop)
    }
    /// Whether all of them have answered.
    pub fn answers(&self, doc: &mut Session) -> bool {
        self.fetch(doc, &|| Ok(())).is_empty()
    }
    /// For a document. One that does not answer is in it with its last known state,
    /// and the window says so.
    pub fn note(&self, doc: &mut Session, what: &str) {
        let silent = self.fetch(doc, &|| Ok(()));
        if let Some(words) = silent_words(&silent) {
            lock(&self.notes).push(format!("{what} · {words}"));
        }
    }
    /// For audio, which would sound as it did before. The user has to want that.
    /// `watch` can end the wait.
    pub fn insist(&self, doc: &mut Session, watch: Option<&Watch>) -> Result<()> {
        let stop = || watch.map_or(Ok(()), Watch::go_on);
        let silent = self.fetch(doc, &stop);
        stop()?;
        let mut known = lock(&self.known);
        let old = known.take();
        if silent.is_empty() {
            return Ok(());
        }
        if old.is_some_and(|(all, t)| all == silent && t.elapsed() < AGAIN) {
            // The user knows, and goes on.
            self.pins.accept();
            return Ok(());
        }
        let all = silent.join(", ");
        *known = Some((silent, Instant::now()));
        Err(format!(
            "{all} did not answer, so its settings may be older than what was heard. Do this \
             once more to go on with them"
        )
        .into())
    }
}
#[derive(Default)]
pub(super) struct Hosts {
    /// Leads to equipment outside.
    socket: equipment::Socket,
    /// What was last known of that.
    wired: u32,
    /// Those of the open session.
    plugs: Option<Plugs>,
    capture: Capture,
    /// What is over, and is still told for a while.
    notes: Vec<(String, Instant)>,
    helper: Option<Helper>,
    folders: Vec<PathBuf>,
    store: PathBuf,
    search: Option<Search>,
    offer: Arc<Offer>,
    /// Saves that wait for the plug-ins, in the order in which they are done.
    asking: VecDeque<Asking>,
    /// What the save that goes on now writes.
    captured: Option<Captured>,
    /// Why nobody looks for plug-ins, and which are not heard as they should be.
    failed: Vec<String>,
    now: Vec<String>,
    /// What playback was prepared again for, successfully or not.
    tried: Option<brotools_engine::SourceStamp>,
    instrument: Option<OpeningInstrument>,
}
struct OpeningInstrument {
    player: std::sync::Weak<crate::Control>,
    track: usize,
    instance: u64,
    since: Instant,
}
impl Drop for Hosts {
    fn drop(&mut self) {
        if let Some(search) = &self.search {
            search.stop.store(true, Relaxed);
        }
    }
}
fn offer_id() -> egui::Id {
    egui::Id::new("plug-ins of others")
}
/// The program beside this one that runs the plug-ins.
fn helper() -> Result<Helper> {
    let name = format!("brotools-plugin-helper{}", std::env::consts::EXE_SUFFIX);
    Ok(Helper::new(std::env::current_exe()?.with_file_name(name)))
}
/// The list of the last scan, beside what else is kept on this computer.
fn store() -> Result<PathBuf> {
    let root = recovery::root()?;
    let folder = root.parent().ok_or("no local state directory")?;
    Ok(folder.join("Plug-ins.json"))
}
/// Has a session without a window open the plug-ins that the last scan has found.
pub(crate) fn pool() -> MediaPool {
    let mut pool = MediaPool::default();
    if let (Ok(helper), Ok(store)) = (helper(), store()) {
        pool.hosts = Some(Arc::new(Plugs::new(helper, List::load(&store))));
    }
    pool
}
impl Hosts {
    /// At the start of the program. The scan runs beside it.
    pub fn load(&mut self) {
        let (Ok(helper), Ok(store)) = (helper(), store()) else {
            return;
        };
        let folders = match std::env::var_os(FOLDERS) {
            Some(own) => std::env::split_paths(&own)
                .filter(|p| p.is_absolute())
                .collect(),
            None => scan::folders(),
        };
        let there = helper.program.is_file();
        self.set(helper, folders, store);
        if there && let Err(e) = self.search(Which::New) {
            self.failed = vec![format!("Plug-ins were not looked for: {e}")];
        }
    }
    /// The same with a helper that has plug-ins of its own, and without any folder.
    #[cfg(test)]
    pub fn for_tests(&mut self, plugs: Plugs) {
        self.install(Some(plugs));
    }
    pub(super) fn set(&mut self, helper: Helper, folders: Vec<PathBuf>, store: PathBuf) {
        let plugs = Plugs::new(helper.clone(), List::load(&store));
        self.offer = Arc::new(Offer {
            list: plugs.list(),
            ..Offer::default()
        });
        self.helper = Some(helper);
        self.install(Some(plugs));
        (self.folders, self.store) = (folders, store);
    }
    pub(super) fn search(&mut self, which: Which) -> Result<()> {
        if self.search.is_some() || self.folders.is_empty() {
            return Ok(());
        }
        let helper = self.helper.clone().ok_or("there is no helper program")?;
        let (folders, store) = (self.folders.clone(), self.store.clone());
        std::fs::create_dir_all(store.parent().ok_or("no local state directory")?)?;
        let seen = Arc::<[AtomicUsize; 2]>::default();
        let stop = Arc::<AtomicBool>::default();
        let (told, ends) = (seen.clone(), stop.clone());
        let bad = which == Which::Bad;
        let worker = thread::Builder::new().name("plug-in search".into());
        let worker = worker.spawn(move || {
            let scan = Scan {
                helper: &helper,
                folders: &folders,
                store: &store,
                limit: scan::LIMIT,
            };
            let which = if bad { Which::Bad } else { Which::New };
            let done = scan.run(which, |_, n, of| {
                told[0].store(n, Relaxed);
                told[1].store(of, Relaxed);
                !ends.load(Relaxed)
            });
            done.map_err(|e| e.to_string())
        })?;
        self.search = Some(Search { worker, seen, stop });
        Ok(())
    }
    fn sources(&self, plugs: Option<&Plugs>) -> equipment::Sources {
        equipment::Sources {
            plugs: plugs.cloned(),
            socket: self.socket.clone(),
        }
    }
    pub fn socket(&self) -> equipment::Socket {
        self.socket.clone()
    }
    /// Players that are prepared with this pool find these plug-ins.
    pub fn equip(&self, plugs: Option<&Plugs>, pool: &mut MediaPool) {
        pool.hosts = Some(Arc::new(self.sources(plugs)));
    }
    /// The plug-ins for the session that is taken up. Another one gets its own, which
    /// `install` puts in place once nothing can fail any more.
    pub fn next(&self, another: bool) -> Option<Plugs> {
        let plugs = self.plugs.as_ref()?;
        Some(if another {
            plugs.fresh()
        } else {
            plugs.clone()
        })
    }
    pub fn install(&mut self, plugs: Option<Plugs>) {
        self.plugs = plugs;
    }
    /// What players were made with. Another one means that they are to be made anew.
    pub fn stamp(&self) -> brotools_engine::SourceStamp {
        self.sources(self.plugs.as_ref()).stamp()
    }
    /// For this copy of the open session, or for a part of it.
    pub fn capture(&self, doc: &Session) -> Capture {
        self.capture_of(self.plugs.as_ref(), doc)
    }
    /// The same for plug-ins that are in no session.
    pub fn capture_of(&self, plugs: Option<&Plugs>, doc: &Session) -> Capture {
        let pins = plugs.map(|p| p.pin(doc));
        Capture {
            pins: pins.unwrap_or_default(),
            ..self.capture.clone()
        }
    }
    /// What is wrong with some of them.
    pub fn words(&self) -> impl Iterator<Item = &String> {
        let notes = self.notes.iter().map(|n| &n.0);
        self.failed.iter().chain(&self.now).chain(notes)
    }
    pub fn plugs(&self) -> Option<&Plugs> {
        self.plugs.as_ref()
    }
    pub fn follow(&self, doc: Option<&Session>) {
        if let (Some(plugs), Some(doc)) = (&self.plugs, doc) {
            plugs.follow(doc);
        }
    }
    /// A save waits for the plug-ins, and the window has to stay for it.
    /// Whether a script waits for the save that was asked for last.
    pub fn is_told(&self) -> bool {
        self.asking.back().is_some_and(|a| a.told)
    }
    pub fn is_asking(&self) -> bool {
        !self.asking.is_empty()
    }
    /// Asks the plug-ins for their states before this is done. Returns whether it has
    /// to wait for that.
    pub fn ask(&mut self, doc: &Session, path: &Path, then: &Action, script: bool) -> Result<bool> {
        let quiet = self.plugs.as_ref().is_none_or(|p| p.is_quiet(doc));
        if quiet && self.asking.is_empty() {
            return Ok(false);
        }
        // The same once more would only write the same.
        let same = |a: &Asking| {
            let what = match (&a.then, then) {
                (Action::Save(a), Action::Save(b)) => a == b,
                (Action::RecoveryCopy, Action::RecoveryCopy) => true,
                _ => false,
            };
            what && a.base == *doc && arm::alike(&a.base, doc)
        };
        if self.asking.back().is_some_and(same) {
            if let Some(last) = self.asking.back_mut() {
                (last.told, last.quiet) = (last.told | script, last.quiet & script);
            }
            return Ok(true);
        }
        let (capture, mut copy) = (self.capture(doc), doc.clone());
        let worker = thread::Builder::new().name("plug-in states".into());
        self.asking.push_back(Asking {
            worker: worker.spawn(move || {
                let silent = capture.fetch(&mut copy, &|| Ok(()));
                (copy, silent)
            })?,
            base: doc.clone(),
            path: path.to_owned(),
            then: then.clone(),
            told: script,
            quiet: script,
        });
        Ok(true)
    }
    /// What the save that is done now writes, if it has waited.
    pub fn captured(&mut self) -> Option<Captured> {
        self.captured.take()
    }
    /// Writes what the plug-ins have said into this. Does not wait.
    pub fn note(&self, doc: &mut Session) {
        if let Some(plugs) = &self.plugs {
            plugs.note(doc);
        }
    }
}
/// What the user is told if some did not say their state.
pub(super) fn silent_words(all: &[String]) -> Option<String> {
    (!all.is_empty()).then(|| {
        format!(
            "{} did not answer, so the last known state was saved",
            all.join(", ")
        )
    })
}
/// Notes in the session where the controls stand that this edit moves, on every track
/// of the group. A plug-in alone knows that as long as nobody has set them.
pub(super) fn explain(plugs: &Plugs, doc: &mut Session, track: usize, slot: usize, next: &Insert) {
    let old = doc.tracks[track].inserts.get(slot);
    let old = old.and_then(|i| i.foreign.as_ref());
    let (Some(old), Some(next)) = (old, &next.foreign) else {
        return;
    };
    let moved = next
        .values
        .all()
        .iter()
        .filter(|v| old.values.get(v.0) != Some(v.1));
    let moved = moved.map(|v| v.0).collect::<Vec<_>>();
    let own = (old.format.clone(), old.id.clone());
    let mut all = match u8::try_from(slot) {
        Ok(n) => doc.followers(track, brotools_engine::Attribute::Plugin(n)),
        Err(_) => Default::default(),
    };
    all.insert(track);
    for i in all {
        let slot = riding::What::slot_on(slot, &doc.tracks[track], &doc.tracks[i]);
        let slot = slot.filter(|&slot| !doc.tracks[i].holds_insert(slot));
        let Some(slot) = slot else { continue };
        let insert = doc.tracks[i].inserts.get_mut(slot);
        let kept = insert.and_then(|i| i.foreign.as_mut());
        let Some(kept) = kept.filter(|k| (&k.format, &k.id) == (&own.0, &own.1)) else {
            continue;
        };
        for &id in &moved {
            if let Some(value) = plugs.value(kept, id) {
                kept.values.found(id, value);
            }
        }
    }
}
/// What the bar of its window says of a plug-in of somebody else, on a track that is
/// `active` or not.
pub(super) fn word(plugs: Option<&Plugs>, own: &Foreign, active: bool) -> &'static str {
    let Some(plugs) = plugs else { return "Missing" };
    let asked = plugs.is_asked_for(own.instance);
    if !asked && !active {
        return "Offline";
    }
    let hosting = plugs.hosting(own.instance);
    if plugs.is_open(own.instance)
        && let Some(hosting) = &hosting
    {
        let all = hosting.statuses();
        let any = |is: fn(State) -> bool| all.iter().any(|s| is(s.state()));
        return match any(|s| s == State::Off) {
            true => "Failed",
            // It is started or opened again.
            false if any(|s| s != State::Running) => "Opening",
            false => "Native",
        };
    }
    let there = |f: (&scan::Found, &Path)| f.0.id == own.id && format(f.1) == own.format;
    // The one from before can play on until the next one is there.
    match hosting.is_some() || plugs.is_opening(own.instance) {
        true => "Opening",
        false if plugs.list().found().any(there) => "Failed",
        false => "Missing",
    }
}
/// An insert for one that was found.
fn fresh(found: &scan::Found, file: &Path) -> Insert {
    Insert {
        foreign: Some(Foreign {
            format: format(file).into(),
            id: found.id.clone(),
            name: found.name.clone(),
            vendor: found.vendor.clone(),
            version: found.version.clone(),
            instrument: found.instrument,
            ..Foreign::default()
        }),
        ..Insert::default()
    }
}
/// The found effects or instruments by their makers. Returns what was chosen.
pub(super) fn searchable_effects(ctx: &egui::Context) -> Vec<(String, Insert)> {
    let Some(offer) = ctx.data(|d| d.get_temp::<Arc<Offer>>(offer_id())) else {
        return vec![];
    };
    offer
        .list
        .found()
        .filter(|(f, _)| !f.instrument && f.not.is_none())
        .map(|(f, file)| {
            let name = if f.name.trim().is_empty() {
                &f.id
            } else {
                &f.name
            };
            (
                format!("{name} · {} ({})", f.vendor, format(file)),
                fresh(f, file),
            )
        })
        .collect()
}
fn makers(ui: &mut egui::Ui, offer: &Offer, instruments: bool) -> Option<Insert> {
    let mut chosen = None;
    let mut makers = std::collections::BTreeMap::<&str, Vec<(&scan::Found, &Path)>>::new();
    let all = offer.list.found();
    for (found, file) in all.filter(|f| f.0.instrument == instruments) {
        let maker = match found.vendor.trim() {
            "" => "Other",
            maker => maker,
        };
        let all = makers.entry(maker).or_default();
        // The same one can be in two folders.
        if !all.iter().any(|f| f.0.id == found.id) {
            all.push((found, file));
        }
    }
    for (maker, mut all) in makers {
        all.sort_by_key(|f| f.0.name.to_lowercase());
        ui.menu_button(maker, |ui| {
            egui::ScrollArea::vertical()
                .max_height(420.)
                .show(ui, |ui| {
                    for (found, file) in all {
                        let name = if found.name.trim().is_empty() {
                            &found.id
                        } else {
                            &found.name
                        };
                        // Many are there in several formats.
                        let text = match format(file) {
                            CLAP => name.clone(),
                            other => format!("{name} ({})", other.to_uppercase()),
                        };
                        let press = ui.add_enabled(found.not.is_none(), egui::Button::new(text));
                        let why = found.not.as_deref().unwrap_or_default();
                        if press.on_disabled_hover_text(why).clicked() {
                            chosen = Some(fresh(found, file));
                            ui.close();
                        }
                    }
                });
        });
    }
    chosen
}
/// The found effects by their makers, and the scan. For a track of notes the instruments come
/// ahead of them. Returns what was chosen.
pub(super) fn menu(ui: &mut egui::Ui, plays: bool) -> Option<Insert> {
    let mut chosen = equipment::menu(ui);
    let Some(offer) = ui.data(|d| d.get_temp::<Arc<Offer>>(offer_id())) else {
        return chosen;
    };
    ui.separator();
    if plays && offer.list.found().any(|f| f.0.instrument) {
        ui.menu_button("Instruments by Maker", |ui| {
            chosen = makers(ui, &offer, true);
        });
    }
    chosen = makers(ui, &offer, false).or(chosen);
    if let Some([n, of]) = offer.scan {
        ui.weak(format!("Looking for plug-ins · {n} of {of}"));
        return chosen;
    }
    if ui.button("Look for Plug-Ins").clicked() {
        offer.wish.store(1, Relaxed);
        ui.close();
    }
    let bad = offer.list.entries.iter();
    let bad = bad.filter(|e| e.here && matches!(e.outcome, Outcome::Crashed | Outcome::Hung));
    let bad = bad.map(|e| e.file.as_str()).collect::<Vec<_>>();
    if !bad.is_empty() {
        let press = ui.button(format!("Try Failed Again ({})", bad.len()));
        if press.on_hover_text(bad.join("\n")).clicked() {
            offer.wish.store(2, Relaxed);
            ui.close();
        }
    }
    chosen
}
/// A slider that shows and takes the names that some values have.
fn named<'a>(slider: egui::Slider<'a>, knob: &'a Knob) -> egui::Slider<'a> {
    let words = &knob.words;
    let shown = |value: f64| match words.name(value) {
        Some(name) => name.to_owned(),
        None if knob.kind.steps => format!("{value} {}", words.unit).trim_end().into(),
        None => knob.text(value),
    };
    // The unit stands behind numbers only.
    let slider = slider
        .suffix("")
        .custom_formatter(move |value, _| shown(value));
    slider.custom_parser(|text| {
        let text = text.trim();
        let number = || {
            text.strip_suffix(&*words.unit)
                .unwrap_or(text)
                .trim()
                .parse()
        };
        let number = number().ok().filter(|x: &f64| x.is_finite());
        number.or_else(|| words.value(text))
    })
}
/// The controls of one as plain sliders. Returns nothing, since the insert itself
/// is changed.
pub(super) fn sliders(ui: &mut egui::Ui, insert: &mut Insert, plugs: Option<&Plugs>) {
    slider_controls(ui, insert, plugs, false);
}
pub(super) fn slider_controls(
    ui: &mut egui::Ui,
    insert: &mut Insert,
    plugs: Option<&Plugs>,
    automation: bool,
) -> Option<(u32, bool)> {
    let kept = insert.foreign.as_mut()?;
    let mut picked = None;
    let clicked = automation.then(|| plugins::automation_click(ui)).flatten();
    // A slider can grab a nearby press outside its painted bounds. Keep the
    // whole bank read-only until a shortcut press has been released.
    let key = ui.id().with(("automation press", kept.instance));
    let mut press = ui.data(|data| data.get_temp::<(egui::Pos2, bool)>(key));
    let down = ui.input(|input| {
        for event in &input.events {
            if let egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
                pos,
            } = event
            {
                press = plugins::automation_keys(*modifiers).map(|enable| (*pos, enable));
            }
        }
        input.pointer.primary_down()
    });
    ui.data_mut(|data| {
        if let Some(start) = press.filter(|_| automation && down) {
            data.insert_temp(key, start);
        } else {
            data.remove::<(egui::Pos2, bool)>(key);
        }
    });
    let reserved = automation && press.is_some();
    let hosting = plugs.and_then(|p| p.hosting(kept.instance));
    egui::Frame::NONE.inner_margin(12).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.;
        ui.heading(&kept.name);
        let trouble = match plugs {
            Some(plugs) => plugs.trouble(kept.instance),
            None => Some("The plug-in is not available here".into()),
        };
        if let Some(why) = trouble {
            ui.label(why);
        }
        let Some(hosting) = hosting else {
            ui.label("Its settings stay with the session.");
            return;
        };
        let mut group = "";
        let values = ui.id().with(("widest value", kept.instance));
        let mut widest = ui.data(|d| d.get_temp(values)).unwrap_or(0_f32);
        let mut names = Vec::new();
        let knobs = hosting.knobs();
        for knob in knobs.iter().filter(|k| !k.kind.hidden) {
            if knob.group != group {
                group = &knob.group;
                ui.label(RichText::new(group).color(DIM));
            }
            let size = vec2(ui.available_width(), 20.);
            let (place, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            // There can be thousands of them.
            if !ui.is_rect_visible(place) {
                continue;
            }
            let own = kept.values.get(knob.id);
            let mut value = own.unwrap_or_else(|| hosting.value(knob));
            let before = value;
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("knob", knob.id))
                    .max_rect(place)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            row.spacing_mut().slider_width = 170.;
            if let Some((origin, mode)) = press
                && place.contains(origin)
                && ui.rect_contains_pointer(place)
                && clicked == Some(mode)
                && riding::plugs::offers(knob)
                && let Some(enable) = clicked
            {
                picked = Some((knob.id, enable));
            }
            let set = row.add_enabled_ui(!reserved && !knob.kind.shows, |ui| {
                let slider = egui::Slider::new(&mut value, knob.least..=knob.most);
                let slider = match knob.kind.steps {
                    true => slider.step_by(1.),
                    false => slider,
                };
                let words = &knob.words;
                let slider = match words.unit.is_empty() {
                    true => slider,
                    false => slider.suffix(format!(" {}", words.unit)),
                };
                let slider = match words.names.is_empty() {
                    true => slider,
                    false => named(slider, knob),
                };
                ui.add(slider)
            });
            widest = widest.max(set.response.rect.right() - place.left());
            names.push((place, knob, set.inner));
            if !reserved && value != before {
                kept.values.insert(knob.id, knob.fits(value));
            }
        }
        ui.data_mut(|d| d.insert_temp(values, widest));
        // They stand in one column, behind the widest value.
        for (place, knob, set) in names {
            let at = place.left() + widest + 8.;
            let ink = match knob.kind.shows {
                true => DIM,
                false => ui.visuals().text_color(),
            };
            let text = RichText::new(&knob.name).color(ink);
            let text = egui::Label::new(text).truncate().selectable(false);
            let mut part = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("name", knob.id))
                    .max_rect(place.with_min_x(at.min(place.right())))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            set.labelled_by(part.add(text).id);
        }
    });
    picked
}

impl Studio {
    /// Has what is prepared in here play, and not only look at the session.
    pub(super) fn sounding<T>(&mut self, prepare: impl FnOnce(&mut Self) -> T) -> T {
        let before = std::mem::replace(&mut self.pool.how, Use::Play);
        let made = prepare(self);
        self.pool.how = before;
        made
    }
    /// Once in each picture, and before anything of it is drawn.
    pub(super) fn poll_hosts(&mut self, ctx: &egui::Context) {
        self.poll_search(ctx);
        self.poll_asking(ctx);
        self.poll_owns(ctx);
        let notes = std::mem::take(&mut *lock(&self.hosts.capture.notes));
        for note in notes {
            self.hosts.notes.push((note, Instant::now()));
        }
        self.hosts.notes.retain(|n| n.1.elapsed() < TELLS);
        self.offer_hardware(ctx);
        let Some(plugs) = self.hosts.plugs.clone() else {
            return self.follow_sources(ctx, false);
        };
        let waits = self.rendering() || self.collection.is_some() || self.suites.busy();
        let Some(doc) = &mut self.doc else { return };
        let quiet = self.ears.is_quiet();
        plugs.still(self.paused && quiet);
        if self.paused && !quiet {
            // Nobody can hear when one of them would be ready.
            plugs.open_waiting();
        }
        // Whatever goes on, they are looked after and what is wrong is told.
        let mut told = plugs.poll(doc);
        let takes = self.tape.live.is_some() || self.recording.is_some();
        if takes && let Some(play) = &self.playback {
            // A take keeps to what it was prepared with.
            let generation = play.stamp.plugins;
            let missing = plugs.missing(doc, generation).into_iter();
            let why = "The plug-in was not open when the take began, and is not heard in it";
            told.now
                .extend(missing.map(|label| format!("{label}: {why}")));
        }
        self.hosts.now = told.now;
        // Nothing may change the session under these.
        let busy = takes || waits || self.mix_before.is_some();
        // A step to undo that is open compares the session with how it was.
        if !busy && plugs.note(doc) {
            self.recovery.changed_by_itself();
        }
        self.follow_sources(ctx, told.anew);
    }
    /// An absent instrument would suppress the built-in voice. Keep that
    /// voice until we can hand off once, with the score at the current frame.
    pub(super) fn defer_instrument(&mut self, doc: &Session) -> bool {
        let (Some(track), Some(play)) = (self.rack.opening_instrument, self.playback.as_ref())
        else {
            return false;
        };
        let Some(kept) = doc
            .tracks
            .get(track)
            .and_then(|t| t.inserts.first())
            .and_then(|s| s.foreign.as_ref())
        else {
            return false;
        };
        self.hosts.instrument = Some(OpeningInstrument {
            player: Arc::downgrade(&play.ctrl),
            track,
            instance: kept.instance,
            since: Instant::now(),
        });
        true
    }

    fn follow_instrument(&mut self, ctx: &egui::Context) -> bool {
        use brotools_engine::plugins::Host;
        let Some(wait) = self.hosts.instrument.take() else {
            return false;
        };
        // Stop, undo and a replacement transport cancel this request.
        let current = self
            .playback
            .as_ref()
            .is_some_and(|p| wait.player.ptr_eq(&Arc::downgrade(&p.ctrl)));
        if !current || self.tape.live.is_some() || self.recording.is_some() {
            return false;
        }
        let same = self.doc.as_ref().is_some_and(|doc| {
            self.timeline_instrument(doc, wait.track)
                && !self.rack.owns.shows(wait.instance)
                && doc.tracks[wait.track].inserts.len() == 1
                && doc.tracks[wait.track]
                    .inserts
                    .first()
                    .filter(|i| !i.bypass && i.key.is_none() && Self::otherwise_native(doc, i))
                    .and_then(|i| i.foreign.as_ref())
                    .is_some_and(|f| f.instance == wait.instance && f.instrument)
        });
        let plugs = self.hosts.plugs();
        let why = if !same {
            "the instrument or transport changed while opening"
        } else if wait.since.elapsed() >= Duration::from_secs(3) {
            "the instrument took too long to open"
        } else if plugs
            .is_some_and(|p| p.is_asked_for(wait.instance) && p.is_opening(wait.instance))
        {
            self.hosts.instrument = Some(wait);
            ctx.request_repaint_after(Duration::from_millis(30));
            return true;
        } else if !plugs
            .filter(|p| p.is_open(wait.instance) && p.fits(wait.instance, false))
            .and_then(|p| p.hosting(wait.instance))
            .is_some_and(|h| h.accepts_notes())
        {
            "the instrument did not open with MIDI input"
        } else {
            // The same native player is still in charge. Only its
            // successor owns this helper, so it may fill the pipeline
            // under the old voice and crossfade at aligned sample times.
            let prior = std::mem::replace(&mut self.rack.editing_chain, true);
            let joined = self.prepare_again();
            self.rack.editing_chain = prior;
            if joined {
                return true;
            }
            "the instrument could not join playback"
        };
        self.leave_off("Stopped");
        self.playback_warning =
            format!("Playback stopped because {why}. Check the insert before playing again.");
        true
    }

    /// Makes anew what plays with plug-ins or equipment that is another by now.
    fn follow_sources(&mut self, ctx: &egui::Context, anew: bool) {
        let takes = self.tape.live.is_some() || self.recording.is_some();
        let waits = self.rendering() || self.collection.is_some() || self.suites.busy();
        let Some(doc) = &self.doc else { return };
        let outside = |i: &Insert| i.foreign.is_some() || i.hardware.is_some();
        let mut all = doc.tracks.iter().flat_map(|t| &t.inserts);
        let any = all.any(outside);
        let wired = self.hosts.stamp().hardware;
        if anew || std::mem::replace(&mut self.hosts.wired, wired) != wired {
            self.ears.stale();
            ctx.request_repaint();
        }
        if self.follow_instrument(ctx) {
            return;
        }
        let stamp = self.hosts.stamp();
        let old = self.playback.as_ref().is_some_and(|p| p.stamp != stamp);
        if any && old && !takes && !waits && self.hosts.tried != Some(stamp) {
            self.hosts.tried = Some(stamp);
            self.prepare_again();
            ctx.request_repaint();
        }
        if any {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
    /// What plays goes on with the plug-ins that are there now.
    /// Returns whether it does.
    pub(super) fn prepare_again(&mut self) -> bool {
        let rolling = |p: &Playback| !p.failed() && !p.ctrl.done.load(Acquire);
        if self.paused || !self.playback.as_ref().is_some_and(rolling) {
            return false;
        }
        let Some(doc) = self.doc.clone() else {
            return false;
        };
        self.cursor = self.playback.as_ref().map_or(0, |p| p.ctrl.reached());
        if self.cursor >= self.end {
            return false;
        }
        let next = self.successor(&doc);
        let Some(mut old) = self.playback.take() else {
            return false;
        };
        let next = next.and_then(|(p, looped)| {
            let count = Default::default();
            self.roll(p, Some(&mut old), count, looped)
        });
        match next {
            Ok(()) => {
                self.retiring = Some((old, Instant::now()));
                true
            }
            Err(e) => {
                self.playback = Some(old);
                self.playback_warning = format!("The plug-ins are not heard yet: {e}");
                false
            }
        }
    }
    fn poll_search(&mut self, ctx: &egui::Context) {
        let hosts = &mut self.hosts;
        let wish = hosts.offer.wish.swap(0, Relaxed);
        if wish > 0 {
            let which = if wish == 2 { Which::Bad } else { Which::New };
            if let Err(e) = hosts.search(which) {
                self.status = format!("Error · {e}");
            }
        }
        if hosts
            .search
            .as_ref()
            .is_some_and(|s| s.worker.is_finished())
            && let Some(search) = hosts.search.take()
        {
            match search.worker.join() {
                Ok(Ok(list)) => {
                    if let Some(plugs) = &hosts.plugs {
                        plugs.set_list(list);
                    }
                }
                Ok(Err(e)) => self.status = format!("Error · plug-ins were not looked for: {e}"),
                Err(_) => self.status = "Error · the search for plug-ins stopped".into(),
            }
        }
        let scan = hosts.search.as_ref().map(|s| {
            ctx.request_repaint_after(Duration::from_millis(200));
            [0, 1].map(|n| s.seen[n].load(Relaxed))
        });
        let list = hosts.plugs.as_ref().map(Plugs::list).unwrap_or_default();
        if scan != hosts.offer.scan || !Arc::ptr_eq(&list, &hosts.offer.list) {
            hosts.offer = Arc::new(Offer {
                list,
                scan,
                wish: AtomicU8::new(0),
            });
        }
        if hosts.plugs.is_some() {
            ctx.data_mut(|d| d.insert_temp(offer_id(), hosts.offer.clone()));
        }
    }
    fn poll_asking(&mut self, ctx: &egui::Context) {
        let Some(asking) = self.hosts.asking.front() else {
            return;
        };
        if !asking.worker.is_finished() {
            ctx.request_repaint_after(Duration::from_millis(20));
            return;
        }
        // A take may have begun, which writes to the session when it ends.
        if self.tape.live.is_some() || self.recording.is_some() || self.rendering() {
            ctx.request_repaint_after(Duration::from_millis(100));
            return;
        }
        let Some(asking) = self.hosts.asking.pop_front() else {
            return;
        };
        ctx.request_repaint();
        let told = asking.told;
        let earlier = self.unwritten.take();
        let done = self.write_asked(asking);
        if told {
            // The window saved this too, so the question is for the user. Nothing is
            // written yet, which is all that the script hears.
            let asks = self.unwritten.as_ref().map(ptx::Unwritten::says);
            let done = done.as_ref().map(drop).map_err(ToString::to_string);
            self.end_script(done.and_then(|()| asks.map_or(Ok(()), Err)));
        }
        self.unwritten = self.unwritten.take().or(earlier);
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// The save itself, now that the plug-ins have answered.
    fn write_asked(&mut self, asking: Asking) -> Result<()> {
        let joined = asking.worker.join();
        let (doc, silent) =
            joined.map_err(|_| "The session was not saved, as the plug-ins could not be asked")?;
        if asking.path != self.path {
            return Err(
                "The session was saved elsewhere meanwhile. Save it once more if you want this too"
                    .into(),
            );
        }
        self.status.clear();
        self.hosts.captured = Some(Captured {
            base: asking.base,
            doc,
        });
        self.note_choice();
        self.scripts.quiet = asking.quiet;
        let done = self.run(asking.then);
        self.scripts.quiet = false;
        self.hosts.captured = None;
        self.note_choice();
        done?;
        if let Some(words) = silent_words(&silent).filter(|_| !self.status.is_empty()) {
            self.status = format!("{} · {words}", self.status);
        }
        Ok(())
    }
}
