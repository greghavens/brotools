//! The Automation window: which kinds of automation the modes write, and what
//! is safe from them. A control that may not be written plays as in read mode.
use super::*;
use brotools_engine::Part;
use riding::preview::Recall;
use riding::{Riding, What, to::To};
use skin::*;
use window::plate;

const SIZE: egui::Vec2 = vec2(102., 341.);
/// A type that is enabled, and one that is being written.
const READY: C = C::from_rgb(110, 30, 30);
const WRITES: C = C::from_rgb(214, 38, 38);

/// The types of automation that can be written or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Type {
    Plugin,
    Object,
    Volume,
    SendLevel,
    Pan,
    SendPan,
    Mute,
    SendMute,
}
impl Type {
    /// Each with its place, its width, its word and its name.
    const ALL: [(Self, [f32; 3], &str, &str); 8] = [
        (Self::Plugin, [6., 50., 45.], "PLUG IN", "Plug-In"),
        (Self::Object, [51., 50., 45.], "OBJ/BUS", "Object/Bus"),
        (Self::Volume, [6., 70., 45.], "VOL", "Volume"),
        (Self::SendLevel, [51., 70., 45.], "S VOL", "Send Level"),
        (Self::Pan, [6., 90., 45.], "PAN", "Pan"),
        (Self::SendPan, [51., 90., 45.], "S PAN", "Send Pan"),
        (Self::Mute, [6., 110., 45.], "MUTE", "Mute"),
        (Self::SendMute, [51., 110., 45.], "S MUTE", "Send Mute"),
    ];
    fn of(what: What) -> Self {
        match what {
            What::Volume => Self::Volume,
            What::Room(None, brotools_engine::Axis::Object) => Self::Object,
            What::Pan(_) | What::Room(None, _) => Self::Pan,
            What::Mute => Self::Mute,
            What::Send(_) => Self::SendLevel,
            What::SendPan(..) | What::Room(Some(_), _) => Self::SendPan,
            What::SendMute(_) => Self::SendMute,
            What::Plugin(..) => Self::Plugin,
        }
    }
}
/// What the window has switched off. A session begins with all of it on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Writing {
    suspended: bool,
    off: [bool; Type::ALL.len()],
}
impl Writing {
    fn enables(self, one: Type) -> bool {
        !self.off[one as usize]
    }
    /// Turns one over, and with `every` all others to the same.
    fn turned(mut self, one: Type, every: bool) -> Self {
        let off = self.enables(one);
        match every {
            true => self.off = [off; Type::ALL.len()],
            false => self.off[one as usize] = off,
        }
        self
    }
}
/// Why no mode writes a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bar {
    Lane,
    Safe,
    Suspended,
    Disabled,
}
impl Bar {
    pub fn why(self) -> &'static str {
        match self {
            Self::Lane => "This automation lane is suspended",
            Self::Safe => "It is Automation Safe",
            Self::Suspended => "Automation is suspended in the Automation window",
            Self::Disabled => "Write-enable it in the Automation window",
        }
    }
}
impl What {
    fn part(self) -> Part {
        match self {
            Self::Plugin(n, _) => Part::Insert(n.into()),
            _ => self.slot().map_or(Part::Output, Part::Send),
        }
    }
}
impl Riding {
    /// What keeps this control from being written in every mode.
    pub fn bar(&self, doc: &Session, i: usize, what: What) -> Option<Bar> {
        if what.suspended(&doc.tracks[i]) {
            Some(Bar::Lane)
        } else if doc.tracks[i].is_safe(what.part()) {
            Some(Bar::Safe)
        } else if self.writing.suspended {
            Some(Bar::Suspended)
        } else {
            let on = self.writing.enables(Type::of(what));
            (!on).then_some(Bar::Disabled)
        }
    }
    /// The mode of the track writes this control.
    pub fn may_write(&self, doc: &Session, i: usize, what: What) -> bool {
        let frozen = what.is_frozen(&doc.tracks[i]);
        self.mode(doc, i).writes() && self.bar(doc, i, what).is_none() && !frozen
    }
}

impl Studio {
    /// Chooses what is written from here on. What was written up to here stays,
    /// and goes back to what was there before as if it were let go.
    pub(super) fn set_writing(&mut self, next: Writing) {
        self.advance();
        self.riding.writing = next;
        let audition = self.riding.memory.previewed() || self.riding.memory.sounds();
        if audition && let Some(doc) = &self.doc {
            self.riding.prune_memory(doc);
        }
        self.hold_back(|riding, doc, i, what| riding.bar(doc, i, what).is_some());
        if audition {
            self.mix();
            self.update_inserts();
        }
        self.ready_writes();
    }
    /// Keeps a part of a track from being written, or lets it be.
    pub(super) fn set_safe(&mut self, i: usize, part: Part, on: bool) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.hold_back(|_, _, n, what| (n, what.part()) == (i, part));
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        next.set_safe(i, part, on)?;
        if next == before {
            return Ok(());
        }
        self.doc = Some(next);
        self.recovery.changed();
        // Write mode can have begun once more.
        self.riding.let_barred_go(self.doc.as_ref());
        self.mix();
        self.ready_writes();
        self.history.record(before);
        let how = if on { "on" } else { "off" };
        self.status = format!("Automation Safe · {how}");
        Ok(())
    }
    fn auto_join(&mut self, manual: bool) {
        if manual {
            self.join_pass();
        } else {
            self.riding.auto_join = !self.riding.auto_join;
        }
    }
    pub(super) fn automation_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.floats.automation {
            return None;
        }
        let shell = window::Shell {
            id: egui::Id::new("Automation"),
            title: "Automation",
            size: SIZE,
            least: SIZE,
        };
        let now = self.riding.writing;
        let writes = Type::ALL.map(|(one, ..)| self.riding.writes_now(|w| Type::of(w) == one));
        let free = free && self.doc.is_some();
        let (mut next, mut on_stop, mut far) = (now, self.riding.on_stop, None);
        let mut recall = None;
        let mut join = None;
        let (stays, key) = window::show(ctx, &shell, |ui| {
            let (all, _) = ui.allocate_exact_size(SIZE, egui::Sense::hover());
            ui.add_enabled_ui(free, |ui| {
                next = face(ui, all, now, writes);
                join = join_button(ui, all, self.riding.auto_join);
                recall = recall_buttons(ui, all, &self.riding.memory);
                far = reaches(
                    ui,
                    all,
                    writes.contains(&true),
                    self.riding.memory.auditioning(),
                    &mut on_stop,
                )
                .or(far);
            });
        });
        self.floats.automation = stays;
        self.riding.on_stop = on_stop;
        if let Some((act, keys)) = recall {
            self.recall_automation(act, keys);
        }
        if let Some(manual) = join {
            self.auto_join(manual);
        }
        if let Some((to, chosen)) = far {
            self.write_to(to, chosen);
        }
        if next != now {
            self.set_writing(next);
        }
        key
    }
}
fn recall_buttons(
    ui: &mut egui::Ui,
    all: Rect,
    m: &riding::preview::Memory,
) -> Option<(Recall, egui::Modifiers)> {
    let mut chosen = None;
    let modifier = ui.ctx().format_modifiers(egui::Modifiers::COMMAND);
    let preview = format!(
        "Audition controls without writing · {modifier}-click to compare · Alt for all, Alt+Shift for selected tracks"
    );
    for (act, y, punch, name, help, on, enabled) in [
        (
            Recall::Preview,
            299.,
            false,
            "Preview",
            preview.as_str(),
            m.enabled,
            true,
        ),
        (
            Recall::Capture,
            319.,
            false,
            "Capture",
            "Remember writing or previewed controls · Alt for all, Alt+Shift for selected tracks",
            m.captured(),
            true,
        ),
        (
            Recall::PunchPreview,
            299.,
            true,
            "Punch Preview",
            "Write previewed controls or prime them for playback",
            m.previewed(),
            m.previewed() && !m.suspended,
        ),
        (
            Recall::PunchCapture,
            319.,
            true,
            "Punch Capture",
            "Recall captured controls into Preview or punch them",
            m.captured(),
            m.captured(),
        ),
    ] {
        let (x, width, size) = if punch {
            (71., 26., 7.5)
        } else {
            (4., 65., 10.)
        };
        let place = Rect::from_min_size(all.min + vec2(x, y), vec2(width, 17.));
        let color = if matches!(act, Recall::Preview) && m.suspended {
            C::from_rgb(206, 143, 35)
        } else {
            C::from_rgb(34, 149, 67)
        };
        let face = Key::new(name, help)
            .lit(on, color)
            .enabled(ui.is_enabled() && enabled);
        let press = key(ui, place, face);
        let ink = if enabled {
            LABEL
        } else {
            LABEL.gamma_multiply(0.45)
        };
        let word = if punch {
            "PUNCH".to_owned()
        } else {
            name.to_uppercase()
        };
        text(ui, place.center(), Align2::CENTER_CENTER, size, ink, &word);
        if press.clicked() {
            chosen = Some((act, window::click_keys(&press)));
        }
    }
    chosen
}
/// Command-click joins now without changing automatic recall.
fn join_button(ui: &mut egui::Ui, all: Rect, on: bool) -> Option<bool> {
    let place = Rect::from_min_size(all.min + vec2(4., 258.), vec2(94., 17.));
    let modifier = ui.ctx().format_modifiers(egui::Modifiers::COMMAND);
    let help =
        format!("Resume the last Latch pass at its stop point · {modifier}-click to join now");
    let face = Key::new("AutoJoin", &help)
        .lit(on, WRITES)
        .enabled(ui.is_enabled());
    let press = plate(ui, place, face, "AUTO JOIN");
    press.clicked().then(|| window::click_keys(&press).command)
}
/// Draws the window. Returns what is enabled after a click.
fn face(ui: &mut egui::Ui, all: Rect, now: Writing, writes: [bool; Type::ALL.len()]) -> Writing {
    let at = |[x, y, wide]: [f32; 3]| Rect::from_min_size(all.min + vec2(x, y), vec2(wide, 17.));
    ui.painter().rect_filled(all, 0., BAR);
    for (y, name) in [
        (33., "Write Enable"),
        (134., "Manual Write"),
        (194., "Write on Stop"),
    ] {
        let place = all.min + vec2(51., y + 8.);
        text(ui, place, Align2::CENTER_CENTER, 10., HEAD, name);
    }
    let mut next = now;
    let help = "Suspend: no automation is written on any track";
    let suspend = Key::new("Suspend", help).lit(now.suspended, WRITES);
    let open = ui.is_enabled();
    let suspend = suspend.enabled(open);
    if plate(ui, at([4., 8., 94.]), suspend, "SUSPEND").clicked() {
        next.suspended = !now.suspended;
    }
    let every = ui.input(|i| i.modifiers.alt);
    let alt = ui.ctx().format_modifiers(egui::Modifiers::ALT);
    for ((one, place, word, name), writes) in Type::ALL.into_iter().zip(writes) {
        let (on, name) = (now.enables(one), format!("{name} Enable"));
        let help = format!("{name} · {alt}-click turns all of them on or off");
        // Suspended ones keep what they are set to, and show it faintly.
        let color = match (now.suspended, writes) {
            (true, _) => READY.gamma_multiply(0.5),
            (_, true) => WRITES,
            _ => READY,
        };
        let face = Key::new(&name, &help).lit(on, color).enabled(open);
        if plate(ui, at(place), face, word).clicked() {
            next = next.turned(one, every);
        }
    }
    let later = |ui: &mut egui::Ui, place, word: &str, name: &str| {
        let help = format!("{name} · not available yet");
        let face = Key::new(name, &help).enabled(false);
        key(ui, at(place), face);
        let ink = LABEL.gamma_multiply(0.45);
        let size = if place[2] < 30. { 7.5 } else { 10. };
        text(
            ui,
            at(place).center(),
            Align2::CENTER_CENTER,
            size,
            ink,
            word,
        );
    };
    later(ui, [4., 278., 94.], "AUTO MATCH", "AutoMatch");
    next
}

/// The buttons that write further than the moment: now, and once a pass is over. Returns
/// one that was clicked, and whether it is for the selected tracks alone.
fn reaches(
    ui: &mut egui::Ui,
    all: Rect,
    writes: bool,
    preview: bool,
    on_stop: &mut Option<(To, bool)>,
) -> Option<(To, bool)> {
    let at = |x: f32, y: f32| Rect::from_min_size(all.min + vec2(x, y), vec2(26., 17.));
    let (open, held) = (ui.is_enabled(), window::mouse_keys_of(ui.ctx()));
    let alt = ui.ctx().format_modifiers(egui::Modifiers::ALT);
    let small = |ui: &mut egui::Ui, place: Rect, face: Key<'_>, word: &str| {
        let ink = match (face.enabled, face.lit) {
            (false, _) => LABEL.gamma_multiply(0.45),
            (_, Some(_)) => C::WHITE,
            _ => LABEL,
        };
        let press = key(ui, place, face);
        text(ui, place.center(), Align2::CENTER_CENTER, 7.5, ink, word);
        press
    };
    let mut far = None;
    for (x, y, word, name, to) in [
        (10., 0., "START", "Start", To::Start),
        (38., 0., "ALL", "All", To::All),
        (66., 0., "END", "End", To::End),
        (23., 19., "PUNCH", "Punch Point", To::Punch),
        (52., 19., "NEXT", "Next Breakpoint", To::Next),
    ] {
        let own = format!("Write Automation to {name}");
        let help = format!("{own} · with {alt} and Shift on the selected tracks alone");
        let available = if preview { to != To::Next } else { writes };
        let face = Key::new(&own, &help).enabled(open && available);
        if small(ui, at(x, 152. + y), face, word).clicked() {
            far = Some((to, held.alt && held.shift));
        }
        let own = format!("{own} on Stop");
        let help = format!("{own} · {alt}-click keeps it on for each pass");
        let now = on_stop.filter(|o| o.0 == to);
        let color = if now.is_some_and(|o| o.1) {
            WRITES
        } else {
            PICKED
        };
        let face = Key::new(&own, &help)
            .lit(now.is_some(), color)
            .enabled(open);
        let x = if x > 23. || y == 0. { x - 1. } else { x };
        if small(ui, at(x, 212. + y), face, word).clicked() {
            // The next point is never for one pass alone.
            let stays = held.alt || to == To::Next;
            *on_stop = now.is_none().then_some((to, stays));
        }
    }
    far
}

#[cfg(test)]
#[path = "auto_window_tests.rs"]
mod tests;
