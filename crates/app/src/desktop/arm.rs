//! Which tracks take the next recording and which play their input. Neither is
//! undone, and only Input Only is saved. The choice of input belongs to the track.
use super::*;
use audio_io::Pick;
use brotools_engine::{Attribute, Input, Kind, Track, midi_heard::Listen};
use skin::*;
use std::collections::BTreeSet;

pub(super) const GREEN: C = C::from_rgb(64, 190, 88);
/// Input Monitor of a track that is heard while it is selected.
pub(super) const DIM: C = C::from_rgb(38, 84, 48);
/// Tracks of notes that can be armed together, or monitored.
const MOST_KEYS: usize = 32;

/// The tracks one click is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reach {
    One,
    Isolated,
    Every,
    Picked,
}
impl Reach {
    pub fn held(keys: egui::Modifiers) -> Self {
        if start::exact(keys, start::START) {
            return Self::Isolated;
        }
        match (keys.alt, keys.shift) {
            (true, true) => Self::Picked,
            (true, false) => Self::Every,
            _ => Self::One,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Press {
    Record(Reach),
    /// Keep the track from being recorded, or stop doing so.
    Safe(Reach),
    Input(Reach),
    Timing(Reach),
    /// Record the track in the background of a TrackPunch pass, or not.
    Punch(Reach),
}
#[derive(Clone, Default)]
pub(super) struct Arm {
    pub on: BTreeSet<usize>,
    /// The same for tracks that record keyboards.
    keys: BTreeSet<usize>,
    safe: BTreeSet<usize>,
    /// Input Only. The others are in Auto Input.
    input: BTreeSet<usize>,
    /// Ready to be punched, whether or not they are in `on`.
    punch: BTreeSet<usize>,
    /// Tracks of notes that play what keyboards do, armed or not. They go on
    /// playing their recordings, unlike those in `input`.
    monitor: BTreeSet<usize>,
    /// Monitor these tracks in time with the compensated mix.
    pub aligned: BTreeSet<usize>,
    /// Arming a track takes it from the others.
    pub single: bool,
}
/// What the buttons of one track show.
#[derive(Clone, Copy, Default)]
pub(super) struct Lamp {
    pub on: bool,
    pub safe: bool,
    pub input: bool,
    pub direct: bool,
    pub aligned: bool,
    pub hw_bypassed: bool,
    pub instrument: bool,
    /// Its keyboard is heard only because the track is selected.
    pub follows: bool,
    /// The buttons are those of TrackPunch.
    pub track: bool,
    pub punch: bool,
    /// Whether the picked tracks can be punched, and whether only some can.
    /// None without a track that this could be asked for.
    pub picked: Option<[bool; 2]>,
    /// It is being recorded.
    pub now: bool,
    /// Channels the chosen device has, once it has been seen.
    pub width: Option<u16>,
}

pub(super) fn records(track: &Track) -> bool {
    track.kind() == Kind::Audio
}
/// Whether the same tracks are in Input Only, which comparing sessions leaves out.
pub(super) fn alike(a: &Session, b: &Session) -> bool {
    let only = |doc: &Session| {
        let tracks = doc.tracks.iter();
        tracks.map(|t| t.props.input_only.0).collect::<Vec<_>>()
    };
    only(a) == only(b)
}
/// Whether the track can take a recording as things are, and with it the other
/// side of its pair.
pub(super) fn able(doc: &Session, i: usize) -> bool {
    let mut sides = doc.linked([i]).into_iter();
    let free = |n| doc.is_active(n) && doc.tracks[n].frozen.is_none();
    doc.tracks.get(i).is_some_and(records) && sides.all(free)
}
fn plays(track: &Track) -> bool {
    track.kind() == Kind::Instrument
}
/// Whether the track can record keyboards as things are.
pub(super) fn playable(doc: &Session, i: usize) -> bool {
    let track = doc.tracks.get(i);
    track.is_some_and(|t| plays(t) && t.frozen.is_none()) && doc.is_active(i)
}
/// None where the track itself does not tell.
fn stereo(track: &Track) -> Option<bool> {
    if track.take.is_some_and(|t| t.side != 0) {
        return Some(false);
    }
    let both = track.clips.iter().any(|c| c.right.is_some());
    track
        .pan
        .map(|p| p.right.is_some())
        .or(both.then_some(true))
}
fn written(input: Input) -> String {
    let pick = Pick {
        first: input.first,
        stereo: input.stereo,
    };
    format!("In {pick}")
}

impl Arm {
    pub fn has(&self, i: usize) -> bool {
        self.on.contains(&i)
    }
    /// Whether it records its input or keyboards.
    pub fn ready(&self, i: usize) -> bool {
        self.has(i) || self.keys.contains(&i)
    }
    /// The tracks that record keyboards.
    pub fn keys(&self) -> &BTreeSet<usize> {
        &self.keys
    }
    /// The tracks of notes that are heard live, whether or not they record.
    pub fn played(&self) -> BTreeSet<usize> {
        &self.keys | &self.monitor
    }
    /// The tracks that hear their inputs and never their recordings.
    pub fn only(&self) -> &BTreeSet<usize> {
        &self.input
    }
    /// All that a TrackPunch pass records. An armed track is never left out.
    pub fn punchable(&self) -> BTreeSet<usize> {
        &self.on | &self.punch
    }
    pub fn lamp(&self, i: usize, width: Option<u16>) -> Lamp {
        Lamp {
            on: self.ready(i),
            safe: self.safe.contains(&i),
            input: self.input.contains(&i) || self.monitor.contains(&i),
            width,
            ..Default::default()
        }
    }
    fn vca_members(&self, doc: &Session, i: usize, every: bool) -> BTreeSet<usize> {
        let members = doc.led_by(&[i].into());
        members
            .into_iter()
            .filter(|&n| (every || self.has(n)) && able(doc, n))
            .collect()
    }
    pub fn displayed(
        &self,
        doc: &Session,
        i: usize,
        width: Option<u16>,
        tape: &live::Tape,
        direct: bool,
    ) -> Lamp {
        let mut lamp = self.lamp_now(i, width, tape);
        lamp.direct = direct;
        lamp.instrument = plays(&doc.tracks[i]);
        lamp.aligned = doc.is_compensated() && self.aligned.contains(&i);
        if doc.tracks[i].kind() == Kind::Vca {
            let members = self.vca_members(doc, i, false);
            lamp.input = !members.is_empty() && members.is_subset(&self.input);
        }
        lamp
    }
    /// `picked` are the chosen tracks. Audio tracks arm only while `stopped`.
    pub fn press(
        &mut self,
        doc: &Session,
        i: usize,
        picked: &BTreeSet<usize>,
        how: Press,
        stopped: bool,
    ) -> Result<()> {
        let (Press::Record(reach)
        | Press::Safe(reach)
        | Press::Input(reach)
        | Press::Timing(reach)
        | Press::Punch(reach)) = how;
        if matches!(how, Press::Input(_))
            && doc.tracks.get(i).is_some_and(|t| t.kind() == Kind::Vca)
        {
            let mut members =
                self.vca_members(doc, i, matches!(reach, Reach::Every | Reach::Picked));
            if reach == Reach::Picked {
                members.retain(|n| picked.contains(n));
            }
            if members.is_subset(&self.input) {
                self.input.retain(|n| !members.contains(n));
            } else {
                self.input.extend(members);
            }
            return Ok(());
        }
        let timing = matches!(how, Press::Timing(_));
        let midi = playable(doc, i);
        let both = !matches!(how, Press::Punch(_));
        let able = |n| {
            if timing {
                if midi { playable(doc, n) } else { able(doc, n) }
            } else {
                able(doc, n) || both && playable(doc, n)
            }
        };
        // The first picked track, not the clicked one, says which way they turn.
        let mut first = picked.iter().copied().filter(|&n| able(n));
        let i = match reach {
            Reach::Picked => match first.next() {
                Some(i) => i,
                None => return Ok(()),
            },
            // It has nothing to turn on, so it cannot say what its group does.
            Reach::One | Reach::Isolated if !able(i) => return Ok(()),
            _ => i,
        };
        let tracks = match reach {
            Reach::Every => doc.rows().collect(),
            Reach::Isolated => &doc.linked([i]) | &[i].into(),
            Reach::Picked => &doc.linked(picked.iter().copied()) | picked,
            // Mix groups can share these buttons.
            Reach::One => match how {
                Press::Record(_) => doc.followers(i, Attribute::Record),
                Press::Input(_) => doc.followers(i, Attribute::Input),
                Press::Timing(_) | Press::Safe(_) | Press::Punch(_) => {
                    &doc.linked([i]) | &[i].into()
                }
            },
        };
        let tracks = tracks.into_iter().filter(|&n| able(n));
        let mut tracks = tracks.collect::<BTreeSet<_>>();
        if tracks.is_empty() {
            return Ok(());
        }
        let (set, on) = match how {
            Press::Timing(_) => {
                let on = !self.aligned.contains(&i);
                (&mut self.aligned, on)
            }
            Press::Record(_) => {
                let on = !self.lamp(i, None).on;
                let keys = tracks.iter().copied().filter(|&n| playable(doc, n));
                let keys = keys.collect::<BTreeSet<_>>();
                if on && !stopped {
                    // Keyboards can join in at any time.
                    tracks.retain(|n| keys.contains(n));
                    if tracks.is_empty() {
                        return Err("stop playback before enabling a track for recording".into());
                    }
                }
                if on && reach != Reach::Every && self.safe.contains(&i) {
                    return Err("the track is record safe".into());
                }
                let alone =
                    on && stopped && self.single && matches!(reach, Reach::One | Reach::Isolated);
                let mut new = match (alone, on) {
                    (true, _) => keys.clone(),
                    (_, true) => &self.keys | &keys,
                    _ => &self.keys - &keys,
                };
                new.retain(|n| !self.safe.contains(n));
                if on && new.len() > MOST_KEYS {
                    return Err(format!("up to {MOST_KEYS} MIDI tracks can record together").into());
                }
                tracks.retain(|n| !keys.contains(n));
                self.keys = new;
                if alone {
                    self.on.clear();
                }
                (&mut self.on, on)
            }
            Press::Safe(_) => {
                let on = !self.safe.contains(&i);
                (&mut self.safe, on)
            }
            Press::Input(_) => {
                let on = !self.lamp(i, None).input;
                let keys = tracks.iter().copied().filter(|&n| playable(doc, n));
                let keys = keys.collect::<BTreeSet<_>>();
                if on && self.monitor.union(&keys).count() > MOST_KEYS {
                    return Err(format!("up to {MOST_KEYS} MIDI tracks can be monitored").into());
                }
                tracks.retain(|n| !keys.contains(n));
                match on {
                    true => self.monitor.extend(keys),
                    false => self.monitor.retain(|n| !keys.contains(n)),
                }
                (&mut self.input, on)
            }
            Press::Punch(_) => {
                let on = !self.punch.contains(&i);
                if on && reach != Reach::Every && self.safe.contains(&i) {
                    return Err("the track is record safe".into());
                }
                (&mut self.punch, on)
            }
        };
        match on {
            true => set.extend(tracks),
            false => set.retain(|n| !tracks.contains(n)),
        }
        self.on.retain(|n| !self.safe.contains(n));
        self.keys.retain(|n| !self.safe.contains(n));
        self.punch.retain(|n| !self.safe.contains(n));
        Ok(())
    }
    /// The same, with what the transport does.
    pub fn lamp_now(&self, i: usize, width: Option<u16>, tape: &live::Tape) -> Lamp {
        let track = tape.mode == live::Mode::Track;
        Lamp {
            track,
            punch: track
                && (self.punch.contains(&i) || tape.live.as_ref().is_some_and(|l| l.holds(i))),
            now: (tape.live.as_ref()).is_some_and(|l| l.takes_over(i) || l.keys.open(i)),
            ..self.lamp(i, width)
        }
    }
    /// See `Lamp::picked`. The first one decides, as it does for a click.
    pub fn picked_punch(&self, doc: &Session, picked: &BTreeSet<usize>) -> Option<[bool; 2]> {
        let mut able = picked.iter().filter(|&&i| able(doc, i));
        let on = self.punch.contains(able.next()?);
        Some([on, able.any(|i| self.punch.contains(i) != on)])
    }
    /// Arm the next track of notes in place of this one, or of the only one
    /// that is armed. Nothing happens if there is none.
    pub fn pass_on(&mut self, doc: &Session, from: Option<usize>, back: bool) {
        let only = self.keys.first().filter(|_| self.keys.len() == 1);
        let armed = from.filter(|i| self.keys.contains(i));
        let Some(from) = armed.or(only.copied()) else {
            return;
        };
        let able = |i: &usize| playable(doc, *i) && doc.is_shown(*i) && !self.safe.contains(i);
        let to = match back {
            true => (0..from).rev().find(able),
            false => (from + 1..doc.tracks.len()).find(able),
        };
        if let Some(to) = to {
            self.keys.remove(&from);
            self.keys.insert(to);
        }
    }
    /// Between Auto Input and Input Only for every track that records.
    pub fn turn_input(&mut self) {
        self.set_input(!self.on.is_subset(&self.input));
    }
    /// Input Only or Auto Input for every track that records.
    pub fn set_input(&mut self, only: bool) {
        match only {
            true => self.input.extend(&self.on),
            false => self.input.retain(|n| !self.on.contains(n)),
        }
    }
    /// Whether any track records, and whether any has its Input Monitor on.
    pub fn any(&self) -> [bool; 2] {
        let input = !self.input.is_empty() || !self.monitor.is_empty();
        [!self.on.is_empty(), input]
    }
    /// A session that is opened has no track of notes monitored by hand, even if
    /// it is the one that was open.
    pub fn end_monitor(&mut self) {
        self.monitor.clear();
    }
    /// The session is read from its file, with the tracks that were in Input Only.
    pub fn open(&mut self, doc: &Session) {
        let only = |i: &usize| doc.tracks[*i].props.input_only.0 && able(doc, *i);
        self.input = (0..doc.tracks.len()).filter(only).collect();
    }
    /// The session keeps these for its file. Returns whether that is new to it.
    pub fn keep(&self, doc: &mut Session) -> bool {
        let mut new = false;
        for (i, track) in doc.tracks.iter_mut().enumerate() {
            let on = self.input.contains(&i);
            new |= std::mem::replace(&mut track.props.input_only.0, on) != on;
        }
        new
    }
    /// Another session starts afresh.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Follow the tracks to their new places. See `Solo::places`.
    pub fn follow(&mut self, places: &[Option<usize>], after: &Session) {
        for set in [
            &mut self.on,
            &mut self.keys,
            &mut self.safe,
            &mut self.input,
            &mut self.punch,
            &mut self.monitor,
            &mut self.aligned,
        ] {
            let moved = set.iter().filter_map(|&i| places.get(i).copied().flatten());
            let fit = moved.filter(|&n| able(after, n) || playable(after, n));
            *set = fit.collect();
        }
        // A track can turn into one of the other kind.
        for set in [&mut self.on, &mut self.input, &mut self.punch] {
            set.retain(|&n| able(after, n));
        }
        for set in [&mut self.keys, &mut self.monitor] {
            set.retain(|&n| playable(after, n));
        }
    }
}

/// The face of a button that is armed. Its dark half still tells it from one
/// that is not.
pub(super) const DARK: C = C::from_rgb(128, 30, 30);
/// Red by turns with another face.
pub(super) fn flash(ui: &egui::Ui, other: C) -> C {
    if blink(ui) { RED } else { other }
}
/// Every other half second.
pub(super) fn blink(ui: &egui::Ui) -> bool {
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    ui.input(|i| i.time).rem_euclid(1.) < 0.5
}
/// The buttons left of solo and mute.
pub(super) fn buttons(
    ui: &mut egui::Ui,
    [record, input]: [Rect; 2],
    track: &Track,
    lamp: Lamp,
) -> Option<Press> {
    if track.kind() == Kind::Vca {
        return input_button(
            ui,
            input,
            lamp,
            true,
            "Input Monitor · armed member tracks, Alt-click all audio members",
        );
    }
    if matches!(
        track.kind(),
        Kind::Folder | Kind::RoutingFolder | Kind::Master
    ) {
        return None;
    }
    let audio = records(track);
    let [safely, all, picked] = [
        egui::Modifiers::COMMAND,
        egui::Modifiers::ALT,
        egui::Modifiers::ALT | egui::Modifiers::SHIFT,
    ]
    .map(|held| ui.ctx().format_modifiers(held));
    let help = format!(
        "Record Enable · {all}-click all, {picked}-click selected, {safely}-click record safe"
    );
    let takes = audio || plays(track);
    let face = Key::new("Record Enable", if takes { &help } else { "" });
    let color = match (lamp.now, lamp.punch, lamp.on) {
        (true, ..) => RED,
        (_, true, true) => flash(ui, toolbar::BLUE),
        (_, true, _) => toolbar::BLUE,
        _ => flash(ui, DARK),
    };
    let lit = lamp.on || lamp.punch || lamp.now;
    let press = key(ui, record, face.lit(lit, color).enabled(takes));
    let keys = window::click_keys(&press);
    let ink = match (takes, lamp.safe) {
        (false, _) => RED.gamma_multiply(0.15),
        // Safe tracks wear a grey button.
        (_, true) => LABEL.gamma_multiply(0.4),
        _ if lit => C::WHITE,
        _ => RED,
    };
    icons::mark(ui, record, "record-enable", ink);
    let start = start::is_held(keys);
    let mut ask = press.clicked().then(|| match (keys.command, start) {
        (true, _) => Press::Safe(Reach::held(keys)),
        (_, true) if audio && lamp.track => Press::Punch(Reach::held(keys)),
        _ => Press::Record(Reach::held(keys)),
    });
    if audio && lamp.track {
        press.context_menu(|ui| {
            for (name, reach) in [
                ("TrackPunch Enable", Reach::One),
                ("TrackPunch Enable All", Reach::Every),
                ("TrackPunch Enable Selected", Reach::Picked),
            ] {
                let [mut on, mixed] = match reach {
                    Reach::Picked => lamp.picked.unwrap_or_default(),
                    _ => [lamp.punch, false],
                };
                let own = egui::Checkbox::new(&mut on, name).indeterminate(mixed);
                let some = reach != Reach::Picked || lamp.picked.is_some();
                if ui.add_enabled(some, own).clicked() {
                    ask = Some(Press::Punch(reach));
                    ui.close();
                }
            }
        });
    }
    let help = format!("Input Monitor · {all}-click all, {picked}-click selected");
    input_button(
        ui,
        input,
        Lamp {
            direct: lamp.direct && audio,
            ..lamp
        },
        takes,
        &help,
    )
    .or(ask)
}
fn input_button(
    ui: &mut egui::Ui,
    input: Rect,
    lamp: Lamp,
    takes: bool,
    help: &str,
) -> Option<Press> {
    let face = Key::new("Input Monitor", if takes { help } else { "" });
    let (lit, color) = match (lamp.input, lamp.follows) {
        _ if lamp.direct => (!lamp.input, GREEN),
        (true, _) if lamp.instrument && lamp.aligned => (true, toolbar::BLUE),
        (true, _) => (true, GREEN),
        (_, dim) => (dim, DIM),
    };
    let press = key(ui, input, face.lit(lit, color).enabled(takes));
    let ink = match (takes, lamp.input != lamp.direct) {
        (false, _) => LABEL.gamma_multiply(0.45),
        (_, true) => C::BLACK,
        _ => LABEL,
    };
    if lamp.direct {
        let word = if lamp.input { "D" } else { "P" };
        text(ui, input.center(), Align2::CENTER_CENTER, 11., ink, word);
    } else {
        icons::mark(ui, input, "input-monitor", ink);
    }
    press.clicked().then(|| {
        let keys = window::click_keys(&press);
        if lamp.instrument && keys.command && start::is_held(keys) {
            Press::Timing(Reach::One)
        } else {
            Press::Input(Reach::held(keys))
        }
    })
}

pub(super) enum Choice {
    Input(Option<Input>),
    /// The keyboard and channel of a MIDI track.
    Listen(Listen),
    /// The device has yet to be seen.
    Scan,
}
fn heard(from: &Listen) -> String {
    match (&from.port, from.channel) {
        (None, None) => "All".into(),
        (Some(port), None) => port.clone(),
        (None, Some(channel)) => format!("All · {}", channel + 1),
        (Some(port), Some(channel)) => format!("{port} · {}", channel + 1),
    }
}
/// The keyboards that are switched on, for the menus of all tracks.
fn boards() -> egui::Id {
    egui::Id::new("keyboards")
}
pub(super) fn show_boards(ctx: &egui::Context, names: &[String]) {
    ctx.data_mut(|d| d.insert_temp(boards(), Arc::<[String]>::from(names)));
}
/// A keyboard and channel, or all. Those that other tracks take are bold.
fn board(ui: &mut egui::Ui, place: Rect, doc: &Session, i: usize) -> Option<Choice> {
    let now = &doc.tracks[i].props.listen;
    let press = tracks::field(ui, place, "Input", &heard(now), !now.is_all());
    let mut ask = None;
    egui::Popup::menu(&press).show(|ui| {
        let others = doc.tracks.iter().enumerate();
        let others = others.filter(|(n, t)| *n != i && plays(t));
        let others = others.map(|(_, t)| &t.props.listen).collect::<Vec<_>>();
        let mut row = |ui: &mut egui::Ui, name: String, to: Listen| {
            let taken = !to.is_all() && others.contains(&&to);
            let name = egui::RichText::new(name);
            let name = if taken { name.strong() } else { name };
            if ui.selectable_label(*now == to, name).clicked() {
                ask = (*now != to).then_some(Choice::Listen(to));
                ui.close();
            }
        };
        row(ui, "All".into(), Listen::default());
        let on = ui.data(|d| d.get_temp::<Arc<[String]>>(boards()));
        let on = on.unwrap_or_default();
        // The chosen one stays in the menu while it is switched off.
        let away = now.port.iter().filter(|p| !on.contains(p));
        for port in on.iter().chain(away) {
            ui.menu_button(port, |ui| {
                let to = |channel| Listen {
                    port: Some(port.clone()),
                    channel,
                };
                row(ui, "All Channels".into(), to(None));
                for channel in 0..16 {
                    row(ui, format!("Channel {}", channel + 1), to(Some(channel)));
                }
            });
        }
        if on.is_empty() {
            ui.weak("Switch keyboards on in Setup > MIDI > Input Devices");
        }
    });
    ask
}
/// The input of a track, chosen from the device's channels or the keyboards.
pub(super) fn source(
    ui: &mut egui::Ui,
    place: Rect,
    doc: &Session,
    i: usize,
    width: Option<u16>,
) -> Option<Choice> {
    let track = &doc.tracks[i];
    if plays(track) {
        return board(ui, place, doc, i);
    }
    if !records(track) {
        tracks::field(ui, place, "Input", &track.name, false);
        return None;
    }
    let named = |i: Input| {
        let name = doc.grouping.hardware.input(i.first, i.stereo);
        name.map_or_else(|| written(i), Into::into)
    };
    let shown = track.input.map_or("no input".into(), named);
    let press = tracks::field(ui, place, "Input", &shown, track.input.is_some());
    let mut ask = (press.clicked() && width.is_none()).then_some(Choice::Scan);
    egui::Popup::menu(&press).show(|ui| {
        let mut row = |ui: &mut egui::Ui, input: Option<Input>| {
            let name = input.map_or("no input".into(), named);
            let now = track.input == input;
            if ui.selectable_label(now, name).clicked() && !now {
                ask = Some(Choice::Input(input));
            }
        };
        row(ui, None);
        let width = width.unwrap_or(0);
        if width == 0 {
            ui.weak("No inputs found");
        }
        let kind = stereo(track);
        egui::ScrollArea::vertical()
            .max_height(420.)
            .show(ui, |ui| {
                let fits = |p: &Pick| kind.is_none_or(|k| p.stereo == k);
                for pick in Pick::all(width, true).filter(fits) {
                    let input = Input {
                        first: pick.first,
                        stereo: pick.stereo,
                    };
                    row(ui, Some(input));
                }
            });
    });
    ask
}

const LATE: &str = "only tracks that were TrackPunch-enabled before Play can be punched";
impl Studio {
    pub(super) fn stopped(&self) -> bool {
        self.tape.live.is_none() && (self.playback.is_none() || self.paused)
    }
    /// The track of notes whose keyboard is heard because it is selected. Step
    /// Input takes the keyboard for itself.
    pub(super) fn follows(&self) -> Option<usize> {
        self.selected_keys()
            .filter(|_| !self.editing.steps.enters())
    }
    /// The same, also while Step Input has the keyboard and is to give it back.
    pub(super) fn selected_keys(&self) -> Option<usize> {
        let doc = self.doc.as_ref().filter(|_| self.preferences.monitor)?;
        let mut chosen = self.chosen().into_iter();
        chosen.find(|&i| playable(doc, i))
    }
    pub(super) fn arm(&mut self, i: usize, how: Press) {
        if let Err(e) = self.press_arm(i, how) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn press_arm(&mut self, i: usize, how: Press) -> Result<()> {
        if let Some(done) = self.arm_live(i, how) {
            return done;
        }
        let (stopped, picked) = (self.stopped(), self.chosen());
        if matches!(how, Press::Record(_))
            && let Some(lanes) = self.tape.live.as_ref().and_then(live::Live::by_track)
        {
            return self.punch_tracks(i, how, &(&picked & &lanes), &lanes);
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if self.tape.live.is_some() && !matches!(how, Press::Input(_)) {
            return Err(live::BUSY.into());
        }
        self.arm.single = !self.preferences.usual.latch && self.tape.live.is_none();
        let before = self.arm.clone();
        let mut new = before.clone();
        new.press(doc, i, &picked, how, stopped)?;
        let late = &(&new.on | &new.punch) - &before.punchable();
        if new.single && self.waiting() && self.tape.mode == live::Mode::Track && !late.is_empty() {
            // The others stay armed for the pass.
            return Err(LATE.into());
        }
        if self.arm.aligned != new.aligned {
            self.ears.stale();
        }
        self.arm = new;
        if self.preferences.disarms && stopped {
            let gone = &before.on - &self.arm.on;
            self.arm.input.retain(|i| !gone.contains(i));
        }
        if self.tape.mode == live::Mode::Track {
            let new = &self.arm.on - &before.on;
            self.arm.punch.extend(new);
            // Play was pressed, although the pass has yet to begin.
            let late = &self.arm.punchable() - &before.punchable();
            if self.waiting() && !late.is_empty() {
                self.arm.on.retain(|n| !late.contains(n));
                self.arm.punch.retain(|n| !late.contains(n));
                return Err(LATE.into());
            }
        }
        Ok(())
    }
    /// Record Enable during a TrackPunch pass, which records these lanes.
    fn punch_tracks(
        &mut self,
        i: usize,
        how: Press,
        picked: &BTreeSet<usize>,
        lanes: &BTreeSet<usize>,
    ) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let one = matches!(how, Press::Record(Reach::One | Reach::Isolated));
        if one && arm::able(doc, i) && !lanes.contains(&i) {
            return Err(LATE.into());
        }
        self.arm.single = false;
        let before = self.arm.clone();
        self.arm.press(doc, i, picked, how, true)?;
        self.arm.on.retain(|n| lanes.contains(n));
        let done = self.follow_buttons();
        if done.is_err() {
            self.arm = before;
        }
        done
    }
    /// Inputs that are heard as soon as a session opens are not to come as a surprise.
    pub(super) fn tell_inputs(&mut self) {
        let Some(doc) = &self.doc else { return };
        let names = self.arm.only().iter();
        let names = names.map(|&i| doc.tracks[i].name.as_str());
        let names = names.collect::<Vec<_>>();
        if !names.is_empty() {
            self.status = format!(
                "{} · Input Monitor is on: {}",
                self.status,
                names.join(", ")
            );
        }
    }
    pub(super) fn choose_source(&mut self, i: usize, choice: Choice) {
        match choice {
            // Looking for devices can disturb the one that records.
            Choice::Scan if self.tape.live.is_some() => {}
            Choice::Scan => self.io.scan(),
            Choice::Input(_) | Choice::Listen(_) if self.tape.live.is_some() => {
                self.status = format!("Error · {}", live::BUSY);
            }
            Choice::Input(_) | Choice::Listen(_) => {
                let Some(doc) = self.doc.as_mut().filter(|d| i < d.tracks.len()) else {
                    return;
                };
                self.mix_before.get_or_insert_with(|| doc.clone());
                match choice {
                    Choice::Listen(from) => doc.tracks[i].props.listen = from,
                    Choice::Input(input) => doc.tracks[i].input = input,
                    Choice::Scan => {}
                }
                self.recovery.changed();
            }
        }
    }
    /// A finished device scan fills the input menus.
    pub(super) fn poll_devices(&mut self, ctx: &egui::Context) {
        // Whoever comes back to the window may have plugged in what was missing.
        let comes = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
        let still = self.stopped() && self.tape.live.is_none() && self.recording.is_none();
        let misses = self.io.misses(true) || self.io.misses(false);
        if misses && still && ctx.input(|i| i.events.iter().any(comes)) {
            self.io.look();
        }
        if self.io.pending.is_some() && !self.setup_open {
            self.io.poll();
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }
    /// The keys for the track with the edit cursor, and for armed tracks.
    pub(super) fn arm_keys(&mut self, ctx: &egui::Context) -> bool {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let pressed =
            |held, key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(held, key)));
        if pressed(Modifiers::ALT, Key::K) {
            self.arm.turn_input();
            return true;
        }
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::T) {
            if self.tape.live.is_none() {
                self.tape.mode = match self.tape.mode {
                    live::Mode::Track => live::Mode::Normal,
                    _ => live::Mode::Track,
                };
            }
            return true;
        }
        let back = pressed(Modifiers::COMMAND, Key::ArrowUp);
        if back || pressed(Modifiers::COMMAND, Key::ArrowDown) {
            self.pass_arming(back);
            return true;
        }
        let how = if pressed(Modifiers::SHIFT, Key::R) {
            Press::Record(Reach::Picked)
        } else if pressed(Modifiers::SHIFT, Key::I) {
            Press::Input(Reach::Picked)
        } else {
            return false;
        };
        if let Some(&i) = self.chosen().first() {
            self.arm(i, how);
        }
        true
    }
}

#[cfg(test)]
#[path = "arm_tests.rs"]
mod tests;
