//! What tracks send to MIDI equipment outside. Each port has a thread of its own, which asks
//! the callback's own clock what is heard and sends each message as its frame comes, so the
//! callback has no part in it, and a slow port holds up no other. What is sent and what the
//! equipment has by then is in `midi_heart`.
use super::midi_heart::{Heart, Lane, Line, Place, Sink, View};
use super::*;
use brotools_engine::{Outlet, Program, Spoken, Track};
use brotools_surface::{Speaks, speakers, timecode::Output};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, SyncSender, sync_channel},
    },
};

const FILE: &str = "midi-outputs.json";
/// Frames that one port can be earlier or later.
const MOST_LATER: i32 = 10_000;
/// How long a port that is not there is left alone, and how often all are listed.
const AGAIN: Duration = Duration::from_secs(1);
const LOOK: Duration = Duration::from_secs(2);
/// Messages of keyboards that can wait, and how many go before the time is looked at again.
const WAITING: usize = 4096;
const BATCH: usize = 256;
/// How long a port may take to end its notes when the program closes.
const LAST: Duration = Duration::from_millis(500);

/// What the system calls a port.
type Id = ((String, String), Option<u64>);
type Opened = std::result::Result<(Sink, Id), String>;
type Names = std::result::Result<Vec<Speaks>, String>;
/// The ports of this computer, or of a test.
#[derive(Clone)]
pub(super) struct Wall {
    pub open: Arc<dyn Fn(&str) -> Opened + Send + Sync>,
    pub list: Arc<dyn Fn() -> Names + Send + Sync>,
}
impl Default for Wall {
    fn default() -> Self {
        let open = |name: &str| -> Opened {
            let mut own = Output::for_notes(name)?;
            let id = (own.port().clone(), own.since());
            Ok((Box::new(move |bytes: &[u8]| own.send(bytes)), id))
        };
        Self {
            open: Arc::new(open),
            list: Arc::new(speakers),
        }
    }
}
/// What is set for one port, whichever session is open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Own {
    /// Samples that it gets everything later.
    later: i32,
    /// The keyboard of this name does not sound by itself, so it hears what is played on it.
    silent: bool,
    beat: bool,
}
type Setup = BTreeMap<String, Own>;
fn written(setup: &Setup) -> Value {
    let own = |o: &Own| json!({"offset": o.later, "local_off": o.silent,"beat_clock":o.beat});
    let all = setup.iter().filter(|s| *s.1 != Own::default());
    all.map(|(name, o)| (name.clone(), own(o))).collect()
}
fn understood(file: &Value) -> Setup {
    let all = file.as_object().into_iter().flatten();
    let most = i64::from(MOST_LATER);
    let own = |v: &Value| Own {
        later: v["offset"]
            .as_i64()
            .map_or(0, |n| n.clamp(-most, most) as i32),
        silent: v["local_off"].as_bool().unwrap_or_default(),
        beat: v["beat_clock"].as_bool().unwrap_or_default(),
    };
    all.map(|(name, v)| (name.clone(), own(v))).collect()
}

/// What the transport does at a moment.
pub(super) enum Stands {
    Nothing,
    At(Place),
    /// It has reached its end by itself, so what is late may still come.
    Over,
}
pub(super) type Clock = Arc<dyn Fn(Instant) -> Stands + Send + Sync>;
fn clock_of(ctrl: Arc<Control>, hz: u32) -> Clock {
    Arc::new(move |now| {
        let Some((beat, since)) = ctrl.beat_on(now, hz) else {
            return Stands::Nothing;
        };
        let Some(since) = since else {
            return if beat.over {
                Stands::Over
            } else {
                Stands::Nothing
            };
        };
        let [start, stop] = beat.round;
        let line = Line {
            run: beat.run,
            began: beat.began,
            round: (start < stop && beat.began < stop).then_some(start..stop),
            end: beat.end,
        };
        let played = line.played(beat.turns, beat.frame) as f64 + since;
        Stands::At((line, played))
    })
}

enum Say {
    Wake,
    /// A message of this keyboard, or none if it is gone.
    Live(Arc<str>, Option<[u8; 3]>),
    /// All that keyboards hold ends.
    Hush,
    /// Everything ends.
    Panic,
}
/// What the window wants of a port, and what it hears back.
#[derive(Default)]
struct Want {
    view: View,
    /// Counts the views.
    count: u64,
    clock: Option<Clock>,
    /// Frames that the last notes can come behind the end.
    tail: u64,
    /// No track has it any more.
    idle: bool,
    /// Something else has it, or the program closes.
    stop: bool,
    /// What could not wait in the queue was lost, so nothing of it counts.
    lost: bool,
    panic: bool,
    /// The system does not have it any more.
    gone: bool,
    /// What is open.
    id: Option<Id>,
    error: Option<String>,
    /// The thread has let go of it.
    over: bool,
}
struct Tube {
    want: Mutex<Want>,
    say: SyncSender<Say>,
}
impl Tube {
    fn want(&self) -> MutexGuard<'_, Want> {
        self.want.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Never waits. What comes behind something lost is lost as well, until the thread has
    /// let go of everything.
    fn say(&self, what: Say) {
        let mut want = self.want();
        let panic = matches!(what, Say::Panic);
        if (want.lost || self.say.try_send(what).is_err()) && !want.stop {
            want.lost = true;
            want.panic |= panic;
        }
    }
}
/// The ends that the window and the keyboards have.
#[derive(Clone, Default)]
pub(super) struct Mouth(Arc<Mutex<BTreeMap<String, Arc<Tube>>>>);
impl Mouth {
    fn tubes(&self) -> MutexGuard<'_, BTreeMap<String, Arc<Tube>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn all(&self, what: impl Fn() -> Say) {
        self.tubes().values().for_each(|t| t.say(what()));
    }
    /// On the thread of a keyboard.
    pub fn play(&self, port: &Arc<str>, bytes: Option<[u8; 3]>) {
        self.all(|| Say::Live(port.clone(), bytes));
    }
    /// Ends what keyboards hold.
    pub fn hush(&self) {
        self.all(|| Say::Hush);
    }
}

/// Follows playback also for what comes behind its end.
#[derive(Default)]
struct Tail(Option<(Instant, Place)>);
impl Tail {
    fn place(
        &mut self,
        clock: Option<&Clock>,
        now: Instant,
        heart: &Heart,
        (most, hz): (u64, u32),
    ) -> Option<Place> {
        match clock.map_or(Stands::Nothing, |c| c(now)) {
            Stands::Nothing => self.0 = None,
            Stands::At(place) => self.0 = Some((now, place)),
            Stands::Over => {
                let (then, (line, played)) = self.0.take()?;
                let gone = now.saturating_duration_since(then).as_secs_f64() * f64::from(hz);
                if gone > (most + u64::from(hz)) as f64 || heart.is_through() {
                    return None;
                }
                let place = (line.clone(), played + gone);
                self.0 = Some((then, (line, played)));
                return Some(place);
            }
        }
        self.0.as_ref().map(|t| t.1.clone())
    }
}
/// The thread of a port.
fn serve(name: &str, tube: &Tube, said: &Receiver<Say>, wall: &Wall) {
    let (mut heart, mut tail) = (Heart::new(name), Tail::default());
    let (mut count, mut next) = (None, Instant::now());
    loop {
        let (view, clock, most, hz, flags) = {
            let mut want = tube.want();
            if want.lost {
                // Nobody adds to it meanwhile.
                while said.try_recv().is_ok() {}
            }
            let new = count != Some(want.count);
            count = Some(want.count);
            let view = new.then(|| want.view.clone());
            let flags = [want.lost, want.panic, want.gone, want.idle, want.stop];
            (want.lost, want.panic, want.gone) = (false, false, false);
            (view, want.clock.clone(), want.tail, want.view.hz, flags)
        };
        let [lost, panic, gone, idle, stop] = flags;
        let clock = clock.filter(|_| !idle && !stop);
        if gone {
            heart.close();
        }
        let work = || -> super::midi_heart::Sent {
            if let Some(view) = view {
                heart.take(view)?;
            }
            if lost {
                heart.leave(|_| true)?;
            }
            if panic {
                heart.silence()?;
            }
            Ok(())
        };
        let mut done = work();
        let wanted = !idle || heart.owes();
        if done.is_ok() && !heart.is_open() && wanted && !stop && Instant::now() >= next {
            next = Instant::now() + AGAIN;
            done = (wall.open)(name).and_then(|(sink, id)| {
                {
                    let mut want = tube.want();
                    (want.id, want.error, want.gone) = (Some(id), None, false);
                }
                let place = tail.place(clock.as_ref(), Instant::now(), &heart, (most, hz));
                heart.open(sink, place)
            });
        }
        let mut wait = Duration::from_millis(if clock.is_some() { 4 } else { 50 });
        if done.is_ok() && heart.is_open() {
            let place = tail.place(clock.as_ref(), Instant::now(), &heart, (most, hz));
            done = heart.turn(place).map(|left| {
                wait = left.map_or(wait, |l| l.clamp(Duration::from_micros(200), wait));
            });
        }
        if let Err(e) = done {
            heart.close();
            next = Instant::now() + AGAIN;
            let mut want = tube.want();
            (want.id, want.error) = (None, Some(e));
        }
        {
            let mut want = tube.want();
            // Another view may have come meanwhile, and with it a track.
            if want.stop && stop || want.idle && idle && !heart.owes() {
                heart.close();
                (want.over, want.id) = (true, None);
                return;
            }
        }
        for n in 0..BATCH {
            let say = if n == 0 {
                said.recv_timeout(wait).ok()
            } else {
                said.try_recv().ok()
            };
            let Some(what) = say else { break };
            let done = match what {
                Say::Wake => Ok(()),
                Say::Live(port, bytes) => heart.play(&port, bytes),
                Say::Hush => heart.leave(|_| true),
                Say::Panic if heart.is_open() => heart.silence(),
                Say::Panic => Ok(()),
            };
            if let Err(e) = done {
                next = Instant::now() + AGAIN;
                tube.want().error = Some(e);
            }
        }
    }
}

/// The window's side.
#[derive(Default)]
pub(super) struct MidiOut {
    pub mouth: Mouth,
    pub(super) wall: Wall,
    setup: Setup,
    beat: Option<Arc<brotools_engine::midi::BeatClock>>,
    file: Option<PathBuf>,
    /// The ports as they were listed last, and the list that was asked for.
    listed: Option<Names>,
    asked: Option<Receiver<Names>>,
    looked: Option<Instant>,
    /// What was taken from the session, and the session that it was.
    lanes: Vec<(u64, Arc<Spoken>)>,
    from: Option<(clip_list::Revision, PathBuf, bool)>,
    /// What a take has in place of what the session holds.
    backing: Option<Vec<Spoken>>,
    last: Option<Arc<Control>>,
    window: bool,
    error: String,
}
impl Drop for MidiOut {
    fn drop(&mut self) {
        let tubes = std::mem::take(&mut *self.mouth.tubes());
        for tube in tubes.values() {
            tube.want().stop = true;
            let _ = tube.say.try_send(Say::Wake);
        }
        // Nothing may go on sounding, and no port may keep the program from closing.
        let end = Instant::now() + LAST;
        while tubes.values().any(|t| !t.want().over) && Instant::now() < end {
            thread::sleep(Duration::from_millis(1));
        }
    }
}
impl MidiOut {
    pub fn load(&mut self) {
        self.file = self.file.take().or_else(|| surfaces::settings(FILE).ok());
        if let Some(Ok(bytes)) = self.file.as_ref().map(std::fs::read) {
            self.setup = understood(&serde_json::from_slice(&bytes).unwrap_or_default());
        }
    }
    fn keep(&mut self) {
        let file = self
            .file
            .as_ref()
            .map(|f| surfaces::keep(f, &written(&self.setup)));
        if let Some(Err(e)) = file {
            self.error = format!("This setup will not be remembered: {e}");
        }
    }
    /// Lists the ports now and then, on a thread of its own, as a system can take long. One
    /// that was pulled out says nothing by itself.
    fn look(&mut self, ctx: &egui::Context) {
        if let Some(from) = &self.asked {
            match from.try_recv() {
                Ok(names) => (self.listed, self.asked) = (Some(names), None),
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => self.asked = None,
            }
        }
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK) {
            self.looked = Some(Instant::now());
            let (to, from) = sync_channel(1);
            let (list, ctx) = (self.wall.list.clone(), ctx.clone());
            let work = move || {
                let _ = to.send(list());
                ctx.request_repaint();
            };
            let thread = thread::Builder::new().name("MIDI outputs".into());
            self.asked = thread.spawn(work).ok().map(|_| from);
        }
        ctx.request_repaint_after(LOOK);
    }
    /// A take begins with this in place of what the session has.
    pub fn take_up(&mut self, backing: Vec<Spoken>) {
        (self.backing, self.from) = (Some(backing), None);
    }
    fn known(&self) -> &[Speaks] {
        let known = self.listed.as_ref().and_then(|l| l.as_ref().ok());
        known.map_or(&[], |l| l)
    }
    /// The keyboard that is the same device as this output. It sounds by itself, unless the
    /// user has said otherwise. Where the system cannot tell, its name has to do.
    fn echo(&self, name: &str) -> Vec<Arc<str>> {
        if self.setup.get(name).is_some_and(|s| s.silent) {
            return vec![];
        }
        let twin = self.known().iter().find(|s| s.name == name);
        match twin {
            Some(s) if s.twin.is_none() => s
                .possible_inputs
                .iter()
                .map(|n| Arc::from(n.as_str()))
                .collect(),
            _ => vec![twin.and_then(|s| s.twin.as_deref()).unwrap_or(name).into()],
        }
    }
    fn tube(&mut self, name: &str) -> Option<Arc<Tube>> {
        let mut tubes = self.mouth.tubes();
        if let Some(tube) = tubes.get(name) {
            return Some(tube.clone());
        }
        let (say, said) = sync_channel(WAITING);
        let tube = Arc::new(Tube {
            want: Default::default(),
            say,
        });
        let (own, wall, called) = (tube.clone(), self.wall.clone(), name.to_owned());
        let thread = thread::Builder::new().name("MIDI output".into());
        match thread.spawn(move || serve(&called, &own, &said, &wall)) {
            Ok(_) => _ = tubes.insert(name.into(), tube.clone()),
            Err(e) => {
                drop(tubes);
                self.error = e.to_string();
                return None;
            }
        }
        Some(tube)
    }
}
/// A port in a menu, and who else has it.
type Listed = Arc<[(String, Option<String>)]>;
fn listed() -> egui::Id {
    egui::Id::new("MIDI output ports")
}
fn looked() -> egui::Id {
    egui::Id::new("MIDI output ports are shown")
}
#[derive(Clone, Debug)]
pub(super) enum Change {
    Outlets(Vec<Outlet>),
    Program(Option<Program>),
}
/// The part of a track's output menu that is for its notes.
pub(super) fn menu(ui: &mut egui::Ui, track: &Track) -> Option<Change> {
    ui.data_mut(|d| d.insert_temp(looked(), Instant::now()));
    let known = ui.data(|d| d.get_temp::<Listed>(listed()));
    let (looks, all) = (known.is_none(), known.unwrap_or_default());
    let now = &track.props.outlets;
    let mut ask = None;
    ui.menu_button("MIDI Output", |ui| {
        if ui.selectable_label(now.is_empty(), "None").clicked() {
            ask = Some(Change::Outlets(vec![]));
            ui.close();
        }
        // Chosen ones stay in the menu while they are away.
        let away = now
            .iter()
            .map(|o| &o.port)
            .filter(|p| !all.iter().any(|a| a.0 == **p));
        let away = away.collect::<BTreeSet<_>>();
        let there = all.iter().map(|(name, user)| (name, user.as_deref()));
        for (name, user) in there.chain(away.into_iter().map(|n| (n, Some("not there")))) {
            if let Some(user) = user.filter(|u| *u != "not there") {
                ui.add_enabled(false, egui::Button::new(format!("{name} · used by {user}")));
                continue;
            }
            let title = match user {
                Some(why) => format!("{name} · {why}"),
                None => name.clone(),
            };
            ui.menu_button(title, |ui| {
                for channel in 0..16 {
                    let own = Outlet {
                        port: name.clone(),
                        channel,
                    };
                    let on = now.contains(&own);
                    let press = ui.selectable_label(on, format!("Channel {}", channel + 1));
                    let press = press.on_hover_text("Hold Start to send to several");
                    if press.clicked() {
                        let more = start::is_held(window::click_keys(&press));
                        let mut next = if more { now.clone() } else { vec![] };
                        match on && more {
                            true => next.retain(|o| *o != own),
                            false => next.push(own),
                        }
                        ask = Some(Change::Outlets(next));
                        ui.close();
                    }
                }
            });
        }
        match all.is_empty() {
            true if looks => _ = ui.weak("Looking for MIDI outputs"),
            true => _ = ui.weak("No MIDI outputs were found"),
            false => {}
        }
    });
    let program = track.props.program;
    ui.add_enabled_ui(!now.is_empty(), |ui| {
        ui.menu_button("MIDI Program", |ui| {
            if ui.selectable_label(program.is_none(), "None").clicked() {
                ask = Some(Change::Program(None));
                ui.close();
            }
            for first in (0..128).step_by(16) {
                ui.menu_button(format!("{} to {}", first + 1, first + 16), |ui| {
                    for number in first..first + 16 {
                        let on = program.is_some_and(|p| p.number == number);
                        if ui.selectable_label(on, (number + 1).to_string()).clicked() {
                            let bank = program.and_then(|p| p.bank);
                            ask = Some(Change::Program(Some(Program { bank, number })));
                            ui.close();
                        }
                    }
                });
            }
            if let Some(own) = program {
                ui.separator();
                let mut bank = own.bank.map_or(-1, i32::from);
                let value = egui::DragValue::new(&mut bank)
                    .range(-1..=16_383)
                    .prefix("Bank ");
                let value = value.custom_formatter(|n, _| match n < 0. {
                    true => "None".into(),
                    false => n.to_string(),
                });
                let press = ui.add(value.update_while_editing(false));
                if (press.drag_stopped()
                    || press.lost_focus()
                    || press.changed() && !press.dragged())
                    && bank != own.bank.map_or(-1, i32::from)
                {
                    let bank = u16::try_from(bank).ok();
                    ask = Some(Change::Program(Some(Program { bank, ..own })));
                }
            }
        });
    });
    ask
}

impl Studio {
    pub(super) fn change_outlets(&mut self, i: usize, change: Change) {
        let done = match change {
            Change::Program(program) => self.arrange("Changed the MIDI program", |doc| {
                doc.tracks[i].props.program = program;
                Ok(())
            }),
            // Without an instrument its own tones come and go with this.
            Change::Outlets(to) => {
                self.editing.carry = true;
                let done = self.rework("Changed the MIDI output", |doc, _, _| {
                    doc.tracks[i].props.outlets = to;
                    Ok(BTreeSet::from([i]))
                });
                self.editing.carry = false;
                done
            }
        };
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// All MIDI Notes Off.
    pub(super) fn notes_off(&mut self) {
        self.inputs.thru.hush();
        self.midi_out.mouth.all(|| Say::Panic);
        self.status = "All MIDI notes are off".into();
    }
    /// Ends what keyboards hold, here and outside.
    pub(super) fn hush_keys(&self) {
        self.inputs.thru.hush();
        self.midi_out.mouth.hush();
    }
    /// Who has an output for something else.
    fn taken_outputs(&self) -> BTreeMap<String, String> {
        let boards = self.surfaces.outputs();
        boards.chain(self.sync.outputs()).collect()
    }
    /// What the tracks have by now. What has not changed stays the very same.
    fn speak_anew(&mut self) {
        let takes = self.tape.live.is_some();
        if !takes {
            self.midi_out.backing = None;
        }
        let from = (self.revision(), self.path.clone(), takes);
        if self.midi_out.from.as_ref() == Some(&from) {
            return;
        }
        self.midi_out.from = Some(from);
        self.midi_out.beat = self
            .doc
            .as_ref()
            .filter(|_| self.midi_out.setup.values().any(|o| o.beat))
            .map(|d| Arc::new(self.score.beat_clock(d.sample_rate)));
        let all = match (self.midi_out.backing.clone(), &self.doc) {
            (Some(backing), _) => Ok(backing),
            (None, Some(doc)) => doc.spoken(),
            (None, None) => Ok(vec![]),
        };
        let all = match all {
            Ok(all) => all,
            Err(e) => return self.midi_out.error = e.to_string(),
        };
        let old = std::mem::take(&mut self.midi_out.lanes);
        let tracks = self.doc.iter().flat_map(|d| &d.tracks).collect::<Vec<_>>();
        let lanes = all.into_iter().filter_map(|spoken| {
            let mark = tracks.get(spoken.track)?.props.mark.id()?;
            let same = old.iter().find(|l| l.0 == mark && *l.1 == spoken);
            Some((mark, same.map_or_else(|| Arc::new(spoken), |l| l.1.clone())))
        });
        self.midi_out.lanes = lanes.collect();
    }
    /// Tells the ports what there is to send by now. Once in each picture.
    pub(super) fn poll_midi_out(&mut self, ctx: &egui::Context) {
        let shown = ctx.data(|d| d.get_temp::<Instant>(looked()));
        let shown = self.midi_out.window || shown.is_some_and(|at| at.elapsed() < LOOK);
        let speaks = |d: &Session| d.tracks.iter().any(|t| !t.props.outlets.is_empty());
        let speaks = self.doc.as_ref().is_some_and(speaks);
        let idle = self.midi_out.mouth.tubes().is_empty();
        let clocks = self.doc.is_some() && self.midi_out.setup.values().any(|o| o.beat);
        if idle && !shown && !speaks && !clocks {
            return;
        }
        self.midi_out.look(ctx);
        self.speak_anew();
        let taken = self.taken_outputs();
        if let Some(names) = &self.midi_out.listed {
            let names = names.as_deref().unwrap_or_default().iter();
            let all = names.map(|s| (s.name.clone(), taken.get(&s.name).cloned()));
            ctx.data_mut(|d| d.insert_temp::<Listed>(listed(), all.collect()));
        }
        let hz = self.doc.as_ref().map_or(48_000, |d| d.sample_rate);
        // What has come to its end by itself is still followed, for what is late.
        let plays = self
            .playback
            .as_ref()
            .filter(|_| !self.paused)
            .map(|p| p.ctrl.clone());
        let over = self.midi_out.last.take_if(|c| {
            plays.is_none()
                && self.playback.is_none()
                && c.done.load(Acquire)
                && !c.retire.load(Relaxed)
        });
        self.midi_out.last = plays.or(over);
        let clock = self.midi_out.last.clone().map(|ctrl| clock_of(ctrl, hz));
        let hears = self.played_tracks().into_iter().filter_map(|(i, listen)| {
            let doc = self.doc.as_ref()?;
            let props = &doc.tracks.get(i)?.props;
            Some((listen, props.mark.id()?, props.midi_properties.into()))
        });
        let hears = hears.collect::<Vec<_>>();
        let heard = |i: usize| {
            let doc = self.doc.as_ref()?;
            let track = doc.tracks.get(i)?;
            Some(!doc.is_muted(i) && !self.solo.hides(i, track) && !self.replaced(i))
        };
        let lanes = self.midi_out.lanes.iter();
        let lanes =
            lanes.map(|(mark, spoken)| (*mark, spoken.clone(), heard(spoken.track) == Some(true)));
        let lanes = lanes.collect::<Vec<_>>();
        let mut views = BTreeMap::<String, View>::new();
        for (mark, spoken, on) in lanes {
            let ports = spoken
                .to
                .iter()
                .map(|to| to.port.clone())
                .collect::<BTreeSet<_>>();
            for port in ports.into_iter().filter(|p| !taken.contains_key(p)) {
                let own = self.midi_out.setup.get(&port).map_or(0, |s| s.later);
                let view = views.entry(port.clone()).or_insert_with(|| View {
                    lanes: vec![],
                    hears: hears.clone(),
                    echo: self.midi_out.echo(&port),
                    beat: None,
                    hz,
                });
                view.lanes.push(Lane {
                    mark,
                    spoken: spoken.clone(),
                    on,
                    later: spoken.later + i64::from(own) + self.prepared.5,
                });
            }
        }
        if let Some(map) = &self.midi_out.beat {
            for (port, own) in &self.midi_out.setup {
                if own.beat && !taken.contains_key(port) {
                    let view = views.entry(port.clone()).or_insert_with(|| View {
                        hz,
                        ..Default::default()
                    });
                    view.beat = Some((map.clone(), own.later));
                }
            }
        }
        let known = self.midi_out.listed.as_ref().is_some_and(|l| l.is_ok());
        let there = self
            .midi_out
            .known()
            .iter()
            .map(|s| (s.port.clone(), s.since))
            .collect::<Vec<_>>();
        let names = self
            .midi_out
            .mouth
            .tubes()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>();
        for name in names
            .into_iter()
            .chain(views.keys().cloned())
            .collect::<BTreeSet<_>>()
        {
            let view = views.remove(&name);
            let Some(tube) = self.midi_out.tube(&name) else {
                continue;
            };
            let mut want = tube.want();
            if want.over {
                // Another one can begin with the next picture.
                drop(want);
                self.midi_out.mouth.tubes().remove(&name);
                ctx.request_repaint();
                continue;
            }
            want.gone |= known && want.id.as_ref().is_some_and(|id| !there.contains(id));
            want.stop |= taken.contains_key(&name);
            let was = (want.clock.is_some(), want.count, want.idle);
            want.idle = view.is_none();
            let view = view.unwrap_or_default();
            want.tail = view
                .lanes
                .iter()
                .map(|l| l.later.max(0) as u64)
                .max()
                .unwrap_or(0);
            if want.view != view {
                (want.view, want.count) = (view, want.count + 1);
            }
            want.clock.clone_from(&clock);
            let now = (want.clock.is_some(), want.count, want.idle);
            drop(want);
            if now != was {
                let _ = tube.say.try_send(Say::Wake);
            }
        }
        if shown {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
    pub(super) fn open_midi_out(&mut self) {
        (self.midi_out.window, self.midi_out.error) = (true, String::new());
    }
    pub(super) fn asks_midi_out(&self) -> bool {
        self.midi_out.window
    }
    /// The ports with what is set for each.
    pub(super) fn midi_out_window(&mut self, ctx: &egui::Context) {
        let names = self.midi_out.listed.clone().unwrap_or(Ok(vec![]));
        let names = names.map(|all| all.into_iter().map(|s| s.name).collect::<Vec<_>>());
        let taken = self.taken_outputs();
        let tubes = self.midi_out.mouth.tubes().clone();
        let errors = tubes.iter();
        let errors = errors.filter_map(|(n, t)| Some((n.clone(), t.want().error.clone()?)));
        let errors = errors.collect::<BTreeMap<_, _>>();
        let why = names.as_ref().err().cloned();
        // Ports that tracks go to show as well while they are away.
        let tracks = self.doc.iter().flat_map(|d| &d.tracks);
        let wanted = tracks.flat_map(|t| &t.props.outlets);
        let wanted = wanted.map(|o| o.port.clone()).collect::<BTreeSet<_>>();
        let names = names.unwrap_or_default();
        let mut next = self.midi_out.setup.clone();
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Modal::new("midi outputs".into()).show(ctx, |ui| {
            ui.set_width(700.);
            ui.heading("MIDI Output Devices");
if ui.button("Reconnect outputs").on_hover_text("Reopen devices after a quick unplug and reconnect").clicked(){
for tube in self.midi_out.mouth.tubes().values(){tube.want().gone=true;let _=tube.say.try_send(Say::Wake);}
}
            let all = names.iter().chain(next.keys()).chain(&wanted).cloned().collect::<BTreeSet<_>>();
            let list = egui::ScrollArea::vertical().max_height(320.);
            list.show(ui, |ui| {
                egui::Grid::new("midi outputs").num_columns(5).striped(true).show(ui, |ui| {
                    for head in ["Port", "Sample Offset", "Local Off", "Beat Clock", ""] {
                        ui.strong(head);
                    }
                    ui.end_row();
                    for name in &all {
                        ui.label(name);
                        let mut own = next.get(name).copied().unwrap_or_default();
                        let free = !taken.contains_key(name);
                        let value = egui::DragValue::new(&mut own.later);
                        let value = value.range(-MOST_LATER..=MOST_LATER).suffix(" samples");
                        ui.add_enabled(free, value)
                            .on_hover_text("Below zero for equipment that sounds late");
                        let id = ui.id().with(name);
                        ui.push_id((id, 1), |ui| {
                            let tick = egui::Checkbox::without_text(&mut own.silent);
                            ui.add_enabled(free, tick).on_hover_text(
                                "The keyboard of this name is set to Local Off, so it is to hear what is played on it",
                            )
                        });
                        ui.push_id((id,2),|ui|{
                            let tick=egui::Checkbox::without_text(&mut own.beat);
                            ui.add_enabled(free,tick).on_hover_text("Send Start, 24 clocks per quarter note, and Stop")
                        });
                        match (taken.get(name), errors.get(name)) {
                            (Some(user), _) => _ = ui.weak(format!("Used by {user}")),
                            (_, Some(e)) => _ = ui.colored_label(C::LIGHT_RED, e),
                            _ if !names.contains(name) => _ = ui.weak("Not there"),
                            _ => _ = ui.label(""),
                        }
                        ui.end_row();
                        next.insert(name.clone(), own);
                    }
                });
            });
            if all.is_empty() {
                ui.label("No MIDI outputs were found.");
            }
            for e in why.iter().chain(Some(&self.midi_out.error).filter(|e| !e.is_empty())) {
                ui.colored_label(C::LIGHT_RED, e);
            }
            ui.separator();
            close |= ui.button("Done").clicked();
        });
        next.retain(|_, own| *own != Own::default());
        if next != self.midi_out.setup {
            self.midi_out.setup = next;
            self.midi_out.from = None;
            self.midi_out.keep();
        }
        self.midi_out.window = !close;
    }
}
