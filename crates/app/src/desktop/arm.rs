//! Which tracks take the next recording and which play their input. Neither is
//! saved or undone. The choice of input belongs to the track.
use super::*;
use audio_io::Pick;
use brotools_engine::{Attribute, Input, Kind, Track};
use skin::*;
use std::collections::BTreeSet;

pub(super) const GREEN: C = C::from_rgb(64, 190, 88);

/// The tracks one click is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Reach {
    One,
    Every,
    Picked,
}
impl Reach {
    pub fn held(keys: egui::Modifiers) -> Self {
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
}
#[derive(Clone, Default)]
pub(super) struct Arm {
    on: BTreeSet<usize>,
    safe: BTreeSet<usize>,
    /// Input Only. The others are in Auto Input.
    input: BTreeSet<usize>,
}
/// What the buttons of one track show.
#[derive(Clone, Copy, Default)]
pub(super) struct Lamp {
    pub on: bool,
    pub safe: bool,
    pub input: bool,
    /// Channels the chosen device has, once it has been seen.
    pub width: Option<u16>,
}

pub(super) fn records(track: &Track) -> bool {
    track.kind() == Kind::Audio
}
/// Whether the track can take a recording as things are, and with it the other
/// side of its pair.
pub(super) fn able(doc: &Session, i: usize) -> bool {
    let mut sides = doc.linked([i]).into_iter();
    let free = |n| doc.is_active(n) && doc.tracks[n].frozen.is_none();
    doc.tracks.get(i).is_some_and(records) && sides.all(free)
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
    /// The tracks that hear their inputs and never their recordings.
    pub fn only(&self) -> &BTreeSet<usize> {
        &self.input
    }
    pub fn lamp(&self, i: usize, width: Option<u16>) -> Lamp {
        Lamp {
            on: self.has(i),
            safe: self.safe.contains(&i),
            input: self.input.contains(&i),
            width,
        }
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
        let (Press::Record(reach) | Press::Safe(reach) | Press::Input(reach)) = how;
        // The first picked track, not the clicked one, says which way they turn.
        let mut first = picked.iter().copied().filter(|&n| able(doc, n));
        let i = match reach {
            Reach::Picked => match first.next() {
                Some(i) => i,
                None => return Ok(()),
            },
            // It has nothing to turn on, so it cannot say what its group does.
            Reach::One if !able(doc, i) => return Ok(()),
            _ => i,
        };
        let tracks = match reach {
            Reach::Every => (0..doc.tracks.len()).collect(),
            Reach::Picked => doc.linked(picked.iter().copied()),
            // Mix groups can share these buttons.
            Reach::One => match how {
                Press::Record(_) => doc.followers(i, Attribute::Record),
                Press::Input(_) => doc.followers(i, Attribute::Input),
                Press::Safe(_) => doc.linked([i]),
            },
        };
        let tracks = tracks.into_iter().filter(|&n| able(doc, n));
        let tracks = tracks.collect::<BTreeSet<_>>();
        if tracks.is_empty() {
            return Ok(());
        }
        let (set, on) = match how {
            Press::Record(_) => {
                let on = !self.has(i);
                if on && !stopped {
                    return Err("stop playback before enabling a track for recording".into());
                }
                if on && reach != Reach::Every && self.safe.contains(&i) {
                    return Err("the track is record safe".into());
                }
                (&mut self.on, on)
            }
            Press::Safe(_) => {
                let on = !self.safe.contains(&i);
                (&mut self.safe, on)
            }
            Press::Input(_) => {
                let on = !self.input.contains(&i);
                (&mut self.input, on)
            }
        };
        match on {
            true => set.extend(tracks),
            false => set.retain(|n| !tracks.contains(n)),
        }
        self.on.retain(|n| !self.safe.contains(n));
        Ok(())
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
    /// Whether any track records, and whether any is in Input Only.
    pub fn any(&self) -> [bool; 2] {
        [!self.on.is_empty(), !self.input.is_empty()]
    }
    /// Another session starts afresh.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    /// Follow the tracks to their new places. See `Solo::places`.
    pub fn follow(&mut self, places: &[Option<usize>], after: &Session) {
        for set in [&mut self.on, &mut self.safe, &mut self.input] {
            let moved = set.iter().filter_map(|&i| places.get(i).copied().flatten());
            let fit = moved.filter(|&n| able(after, n));
            *set = fit.collect();
        }
    }
}

/// The face of a button that is armed. Its dark half still tells it from one
/// that is not.
pub(super) fn flash(ui: &egui::Ui) -> C {
    ui.ctx().request_repaint_after(Duration::from_millis(250));
    match ui.input(|i| i.time).rem_euclid(1.) < 0.5 {
        true => RED,
        false => C::from_rgb(128, 30, 30),
    }
}
/// The buttons left of solo and mute.
pub(super) fn buttons(
    ui: &mut egui::Ui,
    [record, input]: [Rect; 2],
    track: &Track,
    lamp: Lamp,
) -> Option<Press> {
    if matches!(track.kind(), Kind::Folder | Kind::RoutingFolder | Kind::Vca) {
        return None;
    }
    let audio = records(track);
    let keys = ui.input(|i| i.modifiers);
    let [safely, all, picked] = [
        egui::Modifiers::COMMAND,
        egui::Modifiers::ALT,
        egui::Modifiers::ALT | egui::Modifiers::SHIFT,
    ]
    .map(|held| ui.ctx().format_modifiers(held));
    let help = format!(
        "Record Enable · {all}-click all, {picked}-click selected, {safely}-click record safe"
    );
    let face = Key::new("Record Enable", if audio { &help } else { "" });
    let color = if lamp.on { flash(ui) } else { RED };
    let press = key(ui, record, face.lit(lamp.on, color).enabled(audio));
    let ink = match (audio, lamp.safe) {
        (false, _) => RED.gamma_multiply(0.15),
        // Safe tracks wear a grey button.
        (_, true) => LABEL.gamma_multiply(0.4),
        _ if lamp.on => C::WHITE,
        _ => RED,
    };
    icons::mark(ui, record, "record-enable", ink);
    let mut ask = press.clicked().then(|| match keys.command {
        true => Press::Safe(Reach::held(keys)),
        false => Press::Record(Reach::held(keys)),
    });
    let help = format!("Input Monitor · {all}-click all, {picked}-click selected");
    let face = Key::new("Input Monitor", if audio { &help } else { "" });
    let press = key(ui, input, face.lit(lamp.input, GREEN).enabled(audio));
    let ink = match (audio, lamp.input) {
        (false, _) => LABEL.gamma_multiply(0.45),
        (_, true) => C::BLACK,
        _ => LABEL,
    };
    icons::mark(ui, input, "input-monitor", ink);
    if press.clicked() {
        ask = Some(Press::Input(Reach::held(keys)));
    }
    ask
}

pub(super) enum Choice {
    Input(Option<Input>),
    /// The device has yet to be seen.
    Scan,
}
/// The input of an audio track, chosen from the device's channels.
pub(super) fn source(
    ui: &mut egui::Ui,
    place: Rect,
    track: &Track,
    width: Option<u16>,
) -> Option<Choice> {
    if !records(track) {
        let name = match track.midi {
            Some(_) => "All",
            None => track.name.as_str(),
        };
        tracks::field(ui, place, "Input", name, false);
        return None;
    }
    let shown = track.input.map_or("no input".into(), written);
    let press = tracks::field(ui, place, "Input", &shown, track.input.is_some());
    let mut ask = (press.clicked() && width.is_none()).then_some(Choice::Scan);
    egui::Popup::menu(&press).show(|ui| {
        let mut row = |ui: &mut egui::Ui, input: Option<Input>| {
            let name = input.map_or("no input".into(), written);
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

impl Studio {
    pub(super) fn stopped(&self) -> bool {
        self.tape.live.is_none() && (self.playback.is_none() || self.paused)
    }
    pub(super) fn arm(&mut self, i: usize, how: Press) {
        let (stopped, picked) = (self.stopped(), self.chosen());
        let Some(doc) = &self.doc else { return };
        if self.tape.live.is_some() && !matches!(how, Press::Input(_)) {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        if let Err(e) = self.arm.press(doc, i, &picked, how, stopped) {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn choose_source(&mut self, i: usize, choice: Choice) {
        match choice {
            // Looking for devices can disturb the one that records.
            Choice::Scan if self.tape.live.is_some() => {}
            Choice::Scan => self.io.scan(),
            Choice::Input(_) if self.tape.live.is_some() => {
                self.status = format!("Error · {}", live::BUSY);
            }
            Choice::Input(input) => {
                let Some(doc) = self.doc.as_mut().filter(|d| i < d.tracks.len()) else {
                    return;
                };
                self.mix_before.get_or_insert_with(|| doc.clone());
                doc.tracks[i].input = input;
                self.recovery.changed();
            }
        }
    }
    /// A finished device scan fills the input menus.
    pub(super) fn poll_devices(&mut self, ctx: &egui::Context) {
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
