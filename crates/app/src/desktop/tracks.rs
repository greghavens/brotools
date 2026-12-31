//! What stands to the left of every track, and the lists at the window's sides.
use super::*;
use brotools_engine::{
    AutomationMode, Kind, Pan, Track,
    plugins::{CATALOG, Insert, spec},
};
use skin::*;

/// Which parts of the Edit window are open.
pub(super) struct Show {
    pub inserts: bool,
    /// Inserts F-J and sends F-J have columns of their own.
    pub more_inserts: bool,
    pub sends: bool,
    pub more_sends: bool,
    pub io: bool,
    pub color: bool,
    pub grid: bool,
    pub bars: bool,
    pub minutes: bool,
    pub timecode: bool,
    pub samples: bool,
    pub tempo: bool,
    pub meter: bool,
    pub markers: bool,
    pub tracks: bool,
    pub clips: bool,
}
impl Default for Show {
    fn default() -> Self {
        Self {
            inserts: true,
            more_inserts: false,
            sends: true,
            more_sends: false,
            io: true,
            color: true,
            grid: true,
            bars: true,
            minutes: true,
            timecode: false,
            samples: false,
            tempo: true,
            meter: true,
            markers: true,
            tracks: true,
            clips: true,
        }
    }
}
pub(super) const RULER: f32 = 17.;
const NAME: f32 = 142.;
const RACK: f32 = 75.;
const IO: f32 = 85.;
/// Track heights from mini to jumbo.
pub(super) const HEIGHTS: [(&str, f32); 7] = [
    ("Mini", 23.),
    ("Small", 43.),
    ("Medium small", 61.),
    ("Medium", 97.),
    ("Large", 193.),
    ("Jumbo", 385.),
    ("Extreme", 577.),
];
pub(super) const MEDIUM: f32 = 97.;

impl Show {
    /// The columns between the name and the I/O, from left to right.
    pub fn racks(&self) -> [(bool, &'static str); 4] {
        [
            (self.inserts, "INSERTS A-E"),
            (self.more_inserts, "INSERTS F-J"),
            (self.sends, "SENDS A-E"),
            (self.more_sends, "SENDS F-J"),
        ]
    }
    pub fn header(&self) -> f32 {
        NAME + self.racks().iter().filter(|r| r.0).count() as f32 * RACK
            + f32::from(u8::from(self.io)) * IO
    }
    pub fn rulers(&self) -> f32 {
        let all = [
            self.bars,
            self.minutes,
            self.timecode,
            self.samples,
            self.tempo,
            self.meter,
            self.markers,
        ];
        // The first ruler names the columns, so one is always there.
        all.iter().filter(|on| **on).count().max(1) as f32 * RULER
    }
}

/// What a click on a track's controls asks for.
pub(super) enum Ask {
    /// A take command, given the track it is for.
    Take(fn(usize) -> Action),
    Mix(Box<Track>),
    /// A send with other controls.
    Send(usize, brotools_engine::Send),
    /// Mutes these sends, or has them back, here or on every track.
    MuteSends {
        slots: std::ops::Range<usize>,
        every: bool,
        on: bool,
    },
    /// A hand is on the fader, which may not move yet.
    Touch(riding::What),
    Automation(AutomationMode),
    Solo(solo::Press),
    Arm(arm::Press),
    Source(arm::Choice),
    MuteAll(bool),
    Wire(mix::Wire),
    Rack(usize),
    /// A plug-in window beside the others.
    Another(usize),
    /// The window of a send, and one beside the others.
    SendWindow(usize),
    AnotherSend(usize),
    /// A button is down on these controls of a send in a rack, whose pan was this
    /// just before, and what they ask for.
    Hold {
        touched: Vec<riding::What>,
        origin: Option<Pan>,
        ask: Option<Box<Ask>>,
    },
    /// Opens or closes the view of this send, or of all in its bank.
    Expand {
        slot: usize,
        bank: bool,
    },
    /// Puts out the light of a send, or all lights.
    ClearSend {
        slot: usize,
        every: bool,
    },
    /// Whether the buttons of sends have meters.
    SendMeters(bool),
    Roll,
    Curve,
    Routes,
    High(f32),
    Every(f32),
    /// A click on the name, with the keys held.
    Pick(egui::Modifiers),
    /// The name is being dragged.
    Drag,
    Track(board::Do),
}
pub(super) struct Look<'a> {
    pub show: &'a Show,
    pub solo: bool,
    pub safe: bool,
    pub arm: arm::Lamp,
    pub picked: bool,
    pub doc: &'a Session,
    pub track: usize,
    pub folders: &'a board::Folders,
    pub color: C,
    pub rack: sends::views::Rack<'a>,
    pub level: [f32; 2],
    pub loops: bool,
}

/// A pop-up field with small text and a triangle.
pub(super) fn field(
    ui: &mut egui::Ui,
    at: Rect,
    id: &str,
    value: &str,
    lit: bool,
) -> egui::Response {
    faced(ui, at, id, value, lit, None)
}
/// The same with a colour of its own.
fn faced(
    ui: &mut egui::Ui,
    at: Rect,
    id: &str,
    value: &str,
    lit: bool,
    own: Option<C>,
) -> egui::Response {
    let press = ui.interact(at, ui.id().with(id), egui::Sense::click());
    press.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, id));
    let face = match own {
        Some(own) => own,
        None if press.hovered() => FACE_OVER,
        None => FACE,
    };
    let p = ui.painter();
    p.rect_filled(at, 2., face);
    p.rect_stroke(at, 2., Stroke::new(1_f32, EDGE), egui::StrokeKind::Outside);
    let ink = if lit { C::WHITE } else { LABEL };
    fitted(ui, at.shrink2(vec2(4., 0.)), 10., ink, value);
    press
}
/// Text cut to its place, never spilling into the next control.
pub(super) fn fitted(ui: &egui::Ui, at: Rect, size: f32, color: C, value: &str) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(value.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(at.width());
    let p = ui.painter();
    let galley = p.layout_job(job);
    p.galley(
        pos2(at.left(), at.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}

pub(super) fn art(track: &Track) -> &'static str {
    match track.kind() {
        Kind::Audio => "track-audio",
        Kind::Auxiliary => "track-aux",
        Kind::Instrument => "track-instrument",
        Kind::Folder => "track-folder",
        Kind::RoutingFolder => "track-routing-folder",
        Kind::Vca => "track-vca",
    }
}

/// The controls of one track. Low tracks keep the ones that still fit.
pub(super) fn header(ui: &mut egui::Ui, area: Rect, track: &Track, look: &Look) -> Option<Ask> {
    let mut ask = None;
    let o = area.min;
    let high = area.height();
    let at =
        |top: f32, left: f32, h: f32, w: f32| Rect::from_min_size(o + vec2(left, top), vec2(w, h));
    let p = ui.painter();
    p.rect_filled(area, 0., BAR);
    let strip = at(0., 0., high, 13.);
    let shade = if look.show.color { look.color } else { FACE };
    p.rect_filled(strip, 0., shade.gamma_multiply(0.8));
    let low = high < 40.;
    let line = if low { 15. } else { 16. };
    // Tracks in folders are set in.
    let inset = look.doc.depth(look.track).min(5) as f32 * 7.;
    let place = at(
        if low { 4. } else { 1. },
        15. + inset,
        line,
        if low { 59. } else { 98. } - inset,
    );
    let press = name(ui, place, track, look.picked);
    if press.clicked() {
        ask = Some(Ask::Pick(window::click_keys(&press)));
    } else if press.drag_started() {
        ask = Some(Ask::Drag);
    }
    let kind = track.kind();
    let sounds = !matches!(kind, Kind::Folder | Kind::Vca);
    let sizes = |ui: &mut egui::Ui, ask: &mut Option<Ask>| {
        for (name, size) in HEIGHTS {
            let press = ui.selectable_label(high == size, name);
            if press.clicked() {
                *ask = Some(match window::click_keys(&press).alt {
                    true => Ask::Every(size),
                    false => Ask::High(size),
                });
                ui.close();
            }
        }
        ui.weak("Alt sets every track");
    };
    egui::Popup::context_menu(&press).show(|ui| {
        ask = board::menu(ui, track, look.folders)
            .map(Ask::Track)
            .or(ask.take());
        ui.menu_button("Track Height", |ui| sizes(ui, &mut ask));
        if track.midi.is_some() && ui.button("Open in MIDI Editor").clicked() {
            ask = Some(Ask::Roll);
        }
    });
    let audio = kind == Kind::Audio;
    let place = at(
        if low { 4. } else { 1. },
        if low { 74. } else { 113. },
        line,
        12.,
    );
    if audio {
        let press = field(ui, place, "Playlists", "", false);
        icons::mark(ui, place, "dropdown-small", LABEL);
        egui::Popup::menu(&press).show(|ui| {
            if ui.button("Duplicate as muted take").clicked() {
                ask = Some(Ask::Take(Action::DuplicateTake));
            }
            if let Some(take) = track.take {
                if ui.button("Play this take only").clicked() {
                    ask = Some(Ask::Take(Action::ChooseTake));
                }
                let copy = egui::Button::new("Copy loop to main");
                if take.lane != 0 && ui.add_enabled(look.loops, copy).clicked() {
                    ask = Some(Ask::Take(Action::CompTake));
                }
            }
        });
    }
    // Record, input, solo and mute, always in this order.
    let (top, left, size, gap) = match low {
        true => (3., 90., 15., 1.),
        false => (19., 21., 20., 6.),
    };
    let button = |n: f32| at(top, left + n * (size + gap), size, size);
    let none = Rect::NOTHING;
    let places = match low {
        true => [none, none, button(0.), button(1.)],
        false if !sounds || track.props.folder.is_some() => [none, none, button(2.), button(3.)],
        false => [0., 1., 2., 3.].map(button),
    };
    ask = switches(ui, places, track, (look.solo, look.safe), look.arm).or(ask);
    if track.props.folder.is_some() {
        let place = match low {
            true => at(4., 74., 15., 13.),
            false => at(19., 21., 20., 20.),
        };
        ask = disclosure(ui, place, track, look.track).or(ask);
    }
    if high >= 60. && kind != Kind::Folder {
        let (name, other) = match track.midi {
            Some(_) => ("notes", Some("MIDI Editor")),
            None if audio => ("waveform", None),
            None => ("volume", None),
        };
        let place = at(40., 17., 17., 105.);
        let press = field(ui, place, "Track View", name, true);
        icons::mark(ui, at(40., 110., 17., 10.), "dropdown", LABEL);
        egui::Popup::menu(&press).show(|ui| {
            if let Some(other) = other
                && ui.button(other).clicked()
            {
                ask = Some(Ask::Roll);
            }
            if ui.button("Volume automation").clicked() {
                ask = Some(Ask::Curve);
            }
        });
    }
    if high >= 90. && kind != Kind::Folder {
        let place = at(58., 17., 17., 13.);
        ask = freeze::button(ui, place, look.doc, look.track).or(ask);
        ask = automated(ui, at(58., 63., 17., 59.), track).or(ask);
        let place = at(76., 17., 17., 13.);
        let art = match track.midi {
            Some(_) => "timebase-ticks",
            None => "timebase-samples",
        };
        icons::mark(ui, place, art, LABEL);
        icons::mark(ui, at(76., 34., 17., 13.), self::art(track), LABEL);
    }
    // Two thin bars at the right edge.
    let meter = at(2., 128., high - 4., 12.);
    ui.painter().rect_filled(meter, 0., WELL);
    for (n, level) in look.level.into_iter().enumerate() {
        let full = (1. + 20. * level.max(1e-6).log10() / 60.).clamp(0., 1.);
        let left = meter.left() + 1. + n as f32 * 5.5;
        let bar = Rect::from_min_max(
            pos2(left, meter.bottom() - meter.height() * full),
            pos2(left + 4.5, meter.bottom()),
        );
        let color = if level >= 1. { RED } else { NUMBER };
        ui.painter().rect_filled(bar, 0., color);
    }
    if sounds {
        let press = ui.interact(meter, ui.id().with("meter"), egui::Sense::click());
        ask = sends::views::meter_menu(&press, look.rack.metered).or(ask);
    }
    let slots = (((high - 6.) / 18.) as usize).min(5);
    let mut x = NAME;
    for (column, (on, _)) in look.show.racks().into_iter().enumerate() {
        if !on {
            continue;
        }
        let first = at(4., x + 3., 17., 69.);
        let bank = column % 2 * 5;
        if column > 1 {
            if sounds {
                let bottom = area.bottom() - 3.;
                let own = look.rack.show(ui, first, bank..bank + 5, bottom, track);
                ask = own.or(ask);
            }
            x += RACK;
            continue;
        }
        for n in 0..if sounds { slots } else { 0 } {
            let place = first.translate(vec2(0., 18. * n as f32));
            ask = insert(ui, place, track, n + bank).or(ask);
        }
        x += RACK;
    }
    if look.show.io && kind == Kind::Vca {
        if slots > 0 {
            let place = at(4., x + 3., 17., 79.);
            let act = groups::assignment(ui, place, look.doc, look.track);
            ask = act.map(Ask::Track).or(ask);
        }
        if slots > 3 {
            ask = levels(ui, at(46., x + 4., 36., 77.), track).or(ask);
        }
    } else if look.show.io && sounds {
        if slots > 0 {
            let place = at(4., x + 3., 17., 79.);
            let choice = arm::source(ui, place, look.doc, look.track, look.arm.width);
            ask = choice.map(Ask::Source).or(ask);
        }
        if slots > 1 {
            ask = output(ui, at(22., x + 3., 17., 79.), track, look.rack.paths).or(ask);
        }
        if slots > 3 {
            ask = levels(ui, at(46., x + 4., 36., 77.), track).or(ask);
        }
    }
    let p = ui.painter();
    p.hline(area.x_range(), area.top() + 0.5, (1., C::from_gray(37)));
    p.hline(area.x_range(), area.bottom() - 0.5, (1., RIM));
    p.vline(area.right() - 1., area.y_range(), (1., EDGE));
    if !look.doc.is_active(look.track) {
        p.rect_filled(area, 0., BAR.gamma_multiply(0.55));
    }
    ask
}
/// Opens and closes a folder.
pub(super) fn disclosure(ui: &mut egui::Ui, place: Rect, track: &Track, i: usize) -> Option<Ask> {
    let closed = track.props.folder?.closed;
    let (name, art) = match closed {
        true => ("Open Folder", "disclose-closed"),
        false => ("Close Folder", "disclose-open"),
    };
    let press = key(ui, place, Key::new(name, name));
    icons::mark(ui, place, art, LABEL);
    press
        .clicked()
        .then_some(Ask::Track(board::Do::FoldThis(i)))
}
/// What clicks, drags and the menu on a track's name ask for.
pub(super) fn named(
    press: &egui::Response,
    track: &Track,
    folders: &board::Folders,
) -> Option<Ask> {
    let mut ask = None;
    if press.double_clicked() {
        ask = Some(Ask::Track(board::Do::Rename));
    } else if press.clicked() {
        ask = Some(Ask::Pick(window::click_keys(press)));
    } else if press.drag_started() {
        ask = Some(Ask::Drag);
    }
    egui::Popup::context_menu(press).show(|ui| {
        ask = board::menu(ui, track, folders).map(Ask::Track);
    });
    ask
}
/// The track's name on its plate.
pub(super) fn name(ui: &mut egui::Ui, place: Rect, track: &Track, picked: bool) -> egui::Response {
    let press = ui.interact(place, ui.id().with("name"), egui::Sense::click_and_drag());
    press.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Button, true, picked, &track.name)
    });
    let (back, ink) = match picked {
        true => (HEAD, C::BLACK),
        false => (LIST, C::WHITE),
    };
    ui.painter().rect_filled(place, 2., back);
    fitted(ui, place.shrink2(vec2(4., 0.)), 11., ink, &track.name);
    press.on_hover_text(&track.name)
}
pub(super) fn automated(ui: &mut egui::Ui, place: Rect, track: &Track) -> Option<Ask> {
    let mode = track.props.automation.mode;
    let press = field(ui, place, "Automation", "", true);
    // Green plays and red writes.
    let ink = match mode {
        AutomationMode::Off => LABEL,
        AutomationMode::Read => NUMBER,
        _ => RED,
    };
    // The longest one has no room for more.
    let value = match mode {
        AutomationMode::TouchLatch => mode.name().to_owned(),
        _ => format!("auto {}", mode.name()),
    };
    let mut room = place.shrink2(vec2(4., 0.));
    if place.width() > 64. {
        let arrow = Rect::from_min_max(pos2(place.right() - 13., place.top()), place.max);
        icons::mark(ui, arrow, "dropdown", LABEL);
        room.max.x = arrow.left();
    }
    fitted(ui, room, 10., ink, &value);
    let mut ask = None;
    window::choices(&press, |ui| {
        for (choice, name) in AutomationMode::ALL {
            if ui.selectable_label(choice == mode, name).clicked() {
                ask = Some(Ask::Automation(choice));
            }
        }
        ui.separator();
        ui.add_enabled(false, egui::Button::new("trim"));
    });
    ask
}
/// Record, input, solo and mute, in this order. Places may be left empty.
pub(super) fn switches(
    ui: &mut egui::Ui,
    [record, input, solo_at, mute]: [Rect; 4],
    track: &Track,
    (soloed, safe): (bool, bool),
    lamp: arm::Lamp,
) -> Option<Ask> {
    let mut ask = None;
    let label = |ui: &egui::Ui, at: Rect, ink: C, name: &str| {
        text(ui, at.center(), Align2::CENTER_CENTER, 11., ink, name);
    };
    if record.is_positive() {
        ask = arm::buttons(ui, [record, input], track, lamp).map(Ask::Arm);
    }
    let yellow = C::from_rgb(232, 196, 60);
    let safely = ui.ctx().format_modifiers(egui::Modifiers::COMMAND);
    let all = ui.ctx().format_modifiers(egui::Modifiers::ALT);
    let help = format!("Solo · {safely}-click keeps the track audible, {all}-click solos all");
    let press = key(ui, solo_at, Key::new("Solo", &help).lit(soloed, yellow));
    let ink = match (soloed, safe) {
        (true, _) => C::BLACK,
        // Safe tracks wear a faint button.
        (_, true) => LABEL.gamma_multiply(0.4),
        _ => LABEL,
    };
    label(ui, solo_at, ink, "S");
    if press.clicked() {
        let held = window::click_keys(&press);
        ask = Some(Ask::Solo(match (held.command, held.alt) {
            (true, _) => solo::Press::Safe,
            (_, true) => solo::Press::Every,
            _ => solo::Press::Toggle,
        }));
    }
    let orange = C::from_rgb(226, 128, 38);
    let press = key(ui, mute, Key::new("Mute", "Mute").lit(track.mute, orange));
    label(ui, mute, if track.mute { C::BLACK } else { LABEL }, "M");
    if press.clicked() && window::click_keys(&press).alt {
        ask = Some(Ask::MuteAll(!track.mute));
    } else if press.clicked() {
        let mut next = track.clone();
        next.mute = !next.mute;
        ask = Some(Ask::Mix(Box::new(next)));
    }
    ask
}
/// A letter for each slot, as on the original's racks.
pub(super) fn letter(n: usize) -> String {
    match u8::try_from(n) {
        Ok(n) if n < 26 => char::from(b'A' + n).to_string(),
        _ => (n + 1).to_string(),
    }
}
pub(super) fn insert(ui: &mut egui::Ui, place: Rect, track: &Track, n: usize) -> Option<Ask> {
    let mut ask = None;
    let id = format!("Insert {}", letter(n));
    let Some(now) = track.inserts.get(n) else {
        let press = field(ui, place, &id, "", false);
        // Chains have no gaps, so any free slot takes the next place.
        egui::Popup::menu(&press).show(|ui| {
            egui::ScrollArea::vertical()
                .max_height(420.)
                .show(ui, |ui| {
                    for s in CATALOG {
                        if ui.button(s.name).clicked() {
                            ask = Some(Ask::Wire(mix::Wire::Insert(usize::MAX, s.id)));
                        }
                    }
                });
        });
        return ask;
    };
    let title = Insert::title(now).to_string();
    if track.holds_insert(n) {
        let press = field(ui, place, &id, "", false);
        freeze::held(ui, place, &title);
        let press = press.on_hover_text(format!("{title}\nFrozen"));
        return freeze::insert_menu(&press, track, n);
    }
    let lit = !now.bypass && spec(&now.plugin).is_some();
    // All of ours begin alike, which would fill a narrow slot.
    let short = match place.width() < 50. {
        true => title.strip_prefix("Bro ").unwrap_or(&title),
        false => &title,
    };
    let press = field(ui, place, &id, short, lit).on_hover_text(format!(
        "{title}\nCtrl-click to bypass · Shift-click for another window"
    ));
    if press.clicked() {
        let held = window::click_keys(&press);
        ask = Some(if held.command {
            let mut next = track.clone();
            next.inserts[n].bypass = !now.bypass;
            Ask::Mix(Box::new(next))
        } else if held.shift {
            Ask::Another(n)
        } else {
            Ask::Rack(n)
        });
    }
    freeze::insert_menu(&press, track, n).or(ask)
}
/// What the button of a send shows besides the send.
#[derive(Default)]
pub(super) struct Sent {
    pub level: mix::SendMeter,
    pub metered: bool,
    /// Its controls stand below it.
    pub open: bool,
}
/// The selector, with a menu of paths, and the button beside it.
pub(super) fn send(
    ui: &mut egui::Ui,
    place: Rect,
    track: &Track,
    n: usize,
    paths: &paths::Names,
    look: &Sent,
) -> Option<Ask> {
    let mut ask = None;
    let id = format!("Send {}", letter(n));
    let now = track.routing.sends.get(n).map(groups::resting);
    let now = now.as_ref();
    let (selector, button) = place.split_left_right_at_x(place.left() + 12.);
    let blue = now.filter(|s| s.pre_fader).map(|_| BLUE);
    let press = faced(ui, selector, &format!("{id} selector"), "", false, blue);
    if !look.open {
        icons::mark(ui, selector, "dropdown-small", LABEL);
    }
    let held = window::click_keys(&press);
    if press.clicked() && held.command {
        return Some(Ask::Expand {
            slot: n,
            bank: held.alt,
        });
    }
    egui::Popup::menu(&press).show(|ui| {
        ask = sends::path_menu(ui, track, n, now, paths);
    });
    let [one, all] = [
        egui::Modifiers::COMMAND,
        egui::Modifiers::COMMAND | egui::Modifiers::ALT,
    ]
    .map(|keys| ui.ctx().format_modifiers(keys));
    press.on_hover_text(format!(
        "{id}\n{one}-click for its controls on every track · {all}-click for all five"
    ));
    let muted = now.is_some_and(|s| s.mute);
    let press = faced(ui, button, &id, "", false, muted.then_some(BLUE));
    if let Some(now) = now {
        let ink = match look.level.clipped {
            true => RED,
            false if muted || now.gain > 0. => C::WHITE,
            false => LABEL,
        };
        let narrow = button.width() < 40.;
        let mut room = button.shrink2(vec2(if narrow { 2. } else { 4. }, 0.));
        if look.metered {
            let at = pos2(button.right() - 9., button.top() + 1.5);
            let meter = Rect::from_min_size(at, vec2(6., 14.));
            sends::views::small_meter(ui, meter, look.level);
            room.max.x = meter.left() - 2.;
        }
        match narrow {
            // Dots would take all the room there is.
            true => {
                _ = ui.painter_at(room).text(
                    room.left_center(),
                    Align2::LEFT_CENTER,
                    &now.bus,
                    FontId::proportional(10.),
                    ink,
                )
            }
            false => fitted(ui, room, 10., ink, &now.bus),
        }
        let held = window::click_keys(&press);
        // Control-click on a Mac. Elsewhere that is the Windows key, which the
        // toolkit does not tell of.
        if press.clicked() && held.ctrl && !held.command {
            return Some(Ask::MuteSends {
                slots: n..usize::MAX,
                every: held.alt,
                on: !now.mute,
            });
        }
        if press.clicked() {
            ask = Some(match held.shift {
                true => Ask::AnotherSend(n),
                false => Ask::SendWindow(n),
            });
        }
        let press = press.on_hover_text(format!(
            "{} · {} dB\nShift-click for another window",
            now.bus,
            mix::written(now.gain)
        ));
        egui::Popup::context_menu(&press).show(|ui| {
            if let Some(chosen) = sends::path_menu(ui, track, n, Some(now), paths) {
                ask = Some(chosen);
            }
            if ui.button("More…").clicked() {
                ask = Some(Ask::Routes);
                ui.close();
            }
        });
        return ask;
    }
    egui::Popup::menu(&press).show(|ui| {
        ask = sends::path_menu(ui, track, n, None, paths).or(ask.take());
    });
    ask
}
/// Where the sound of a track comes from.
pub(super) fn output(
    ui: &mut egui::Ui,
    place: Rect,
    track: &Track,
    paths: &paths::Names,
) -> Option<Ask> {
    let mut ask = None;
    let now = track.routing.output.as_deref().unwrap_or("Master");
    let press = field(ui, place, "Output", now, true);
    egui::Popup::menu(&press).show(|ui| {
        let now = &track.routing.output;
        let to = paths.menu(ui, track, Some(now.as_deref()), true);
        if let Some(to) = to.filter(|to| to != now) {
            ask = Some(Ask::Wire(mix::Wire::Output(usize::MAX, to)));
        }
    });
    ask
}
/// Volume and pan as numbers. Drag them, or click to type.
fn levels(ui: &mut egui::Ui, place: Rect, track: &Track) -> Option<Ask> {
    let (mut gain, mut balance, mut pan) = (track.gain, track.balance, track.pan);
    let row = |n: f32| {
        Rect::from_min_size(
            place.min + vec2(24., n * 18.),
            vec2(place.width() - 24., 17.),
        )
    };
    let whole_strip = track.props.vca.is_none();
    let names = if whole_strip {
        &["vol", "pan"][..]
    } else {
        &["vol"]
    };
    for (n, &name) in names.iter().enumerate() {
        let y = row(n as f32).center().y;
        text(
            ui,
            pos2(place.left(), y),
            Align2::LEFT_CENTER,
            10.,
            LABEL,
            name,
        );
    }
    ui.scope(|ui| {
        numbers(ui);
        ui.put(row(0.), mix::decibel_field(&mut gain))
            .on_hover_text("Volume");
        if !whole_strip {
            return;
        }
        let mut split = Pan {
            left: balance,
            right: None,
            center: 0.,
        };
        let sides = pan.as_mut().unwrap_or(&mut split);
        let whole = row(1.);
        let both = sides.right.is_some();
        let half = vec2(whole.width() / if both { 2. } else { 1. }, 17.);
        let left = Rect::from_min_size(whole.min, half);
        ui.put(left, pan_field(&mut sides.left))
            .on_hover_text("Pan");
        if let Some(right) = &mut sides.right {
            let place = left.translate(vec2(half.x, 0.));
            ui.put(place, pan_field(right)).on_hover_text("Right pan");
        }
        if pan.is_none() {
            balance = split.left;
        }
    });
    ((gain, balance, pan) != (track.gain, track.balance, track.pan)).then(|| {
        Ask::Mix(Box::new(Track {
            gain,
            balance,
            pan,
            ..track.clone()
        }))
    })
}
/// Green figures on black, small enough for the narrowest column.
pub(super) fn numbers(ui: &mut egui::Ui) {
    ui.spacing_mut().button_padding = vec2(2., 0.);
    ui.spacing_mut().interact_size = vec2(20., 16.);
    ui.style_mut().override_font_id = Some(FontId::proportional(10.));
    ui.visuals_mut().override_text_color = Some(NUMBER);
    ui.visuals_mut().widgets.inactive.weak_bg_fill = WELL;
}
/// From <100 through 0 to 100>.
pub(super) fn pan_text(pan: f32) -> String {
    match (pan * 100.).round() as i32 {
        0 => "0".into(),
        n if n < 0 => format!("‹{}", -n),
        n => format!("{n}›"),
    }
}
pub(super) fn pan_field(value: &mut f32) -> egui::DragValue<'_> {
    egui::DragValue::new(value)
        .speed(0.01)
        .range(-1.0..=1.0)
        .clamp_existing_to_range(false)
        .custom_formatter(|v, _| pan_text(v as f32))
        .custom_parser(|s| {
            let left = s.contains(['‹', '<']);
            let n = s.trim_matches(|c| "‹›<> ".contains(c)).parse::<f64>();
            n.ok().map(|n| if left { -n.abs() } else { n } / 100.)
        })
}

impl Studio {
    /// The tracks of the session. A dot shows which are audible.
    pub(super) fn track_list(&mut self, ui: &mut egui::Ui) {
        let head = list_head(ui, "TRACKS");
        let Some(doc) = &self.doc else { return };
        let mut act = None;
        let place = Rect::from_min_max(pos2(head.right() - 18., head.top()), head.max);
        let press = ui.interact(place, ui.id().with("tracks menu"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Track List menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        egui::Popup::menu(&press).show(|ui| act = self.list_menu(ui));
        let (chosen, folders) = (self.chosen(), board::Folders::new(doc));
        let (mut asked, mut rows) = (None, Vec::new());
        // Over the heading is ahead of all tracks.
        let view = ui.available_rect_before_wrap().union(head);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for (i, t) in doc.tracks.iter().enumerate() {
                    if doc.is_folded(i) {
                        continue;
                    }
                    let on = chosen.contains(&i);
                    let (r, press) = row(ui, i, on);
                    rows.push((i, r));
                    let ink = |c: C| c.gamma_multiply(if doc.is_active(i) { 1. } else { 0.5 });
                    let dot = Rect::from_min_size(r.min, vec2(14., r.height()));
                    let shows = doc.is_shown(i);
                    let shown = if shows { "show-dot" } else { "hide-dot" };
                    icons::mark(ui, dot, shown, LABEL);
                    let eye = ui.interact(dot, ui.id().with(("show", i)), egui::Sense::click());
                    eye.widget_info(|| {
                        let name = format!("Show {}", t.name);
                        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, shows, name)
                    });
                    if eye.clicked() {
                        use board::Do;
                        let held = window::click_keys(&eye);
                        asked = Some(match (held.alt, held.shift) {
                            (true, true) => (i, Ask::Track(Do::ShowOnly)),
                            (true, _) if shows => (i, Ask::Track(Do::HideAll)),
                            (true, _) => (i, Ask::Track(Do::ShowAll)),
                            _ => (i, Ask::Track(Do::Eye(i))),
                        });
                    }
                    let bar = Rect::from_min_size(r.min + vec2(15., 2.), vec2(4., r.height() - 4.));
                    ui.painter().rect_filled(bar, 0., color(doc, i));
                    let mut left = 21. + doc.depth(i) as f32 * 9.;
                    if let Some(folder) = t.props.folder {
                        let place = Rect::from_min_size(r.min + vec2(left, 0.), vec2(11., 16.));
                        let sense = egui::Sense::click();
                        let fold = ui.interact(place, ui.id().with(("fold", i)), sense);
                        let art = match folder.closed {
                            true => "disclose-closed",
                            false => "disclose-open",
                        };
                        icons::mark(ui, place, art, LABEL);
                        fold.widget_info(|| {
                            let name = format!("Open {}", t.name);
                            let kind = egui::WidgetType::CollapsingHeader;
                            egui::WidgetInfo::selected(kind, true, !folder.closed, name)
                        });
                        if fold.clicked() {
                            asked = Some((i, Ask::Track(board::Do::FoldThis(i))));
                        }
                        left += 12.;
                    }
                    let icon = Rect::from_min_size(r.min + vec2(left, 0.), vec2(14., r.height()));
                    icons::mark(ui, icon, art(t), ink(LABEL));
                    let name = Rect::from_min_max(r.min + vec2(left + 17., 0.), r.max);
                    fitted(ui, name, 11., ink(C::WHITE), &t.name);
                    press.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &t.name)
                    });
                    if let Some(ask) = named(&press, t, &folders) {
                        asked = Some((i, ask));
                    }
                }
            });
        self.drop_tracks(ui, view, &rows, false);
        if let Some(what) = act {
            self.track_do(what);
        }
        match asked {
            // The marks at the side work without choosing the track.
            Some((_, Ask::Track(what @ (board::Do::FoldThis(_) | board::Do::Eye(_))))) => {
                self.track_do(what);
            }
            Some((i, ask)) => {
                if matches!(ask, Ask::Pick(_)) {
                    self.reveal = Some(i);
                }
                self.answer(i, ask);
            }
            None => {}
        }
    }
    /// Every recording the session uses. Click one to go to it.
    pub(super) fn clip_list(&mut self, ui: &mut egui::Ui) {
        let head = list_head(ui, "CLIPS");
        let place = head.right_center() - vec2(26., 0.);
        let place = Rect::from_center_size(place, vec2(32., 12.));
        let on = self.board.focus == focus::Focus::Clips;
        if field(ui, place, "Clip List Keyboard Focus", "a–z", on).clicked() {
            self.board.press_focus(focus::Focus::Clips);
        }
        let Some(doc) = &self.doc else { return };
        let (mut go, mut held) = (None, None);
        let mut names = std::collections::BTreeMap::new();
        for (i, t) in doc.tracks.iter().enumerate() {
            for (j, c) in t.clips.iter().enumerate() {
                names.entry(row_of(c)).or_insert((Some((i, j)), c));
            }
        }
        for c in &doc.loose {
            // The whole recording is what gets dragged, not a trimmed copy.
            let row = names.entry(row_of(c)).or_insert((None, c));
            row.1 = c;
        }
        let names = names.into_iter().collect::<Vec<_>>();
        // Recordings of the same name also show their folder.
        let label = |n: usize| {
            let (name, media, right) = &names[n].0;
            let twin = |m: Option<usize>| {
                let other = m.and_then(|m| names.get(m));
                other.is_some_and(|o| o.0.0 == *name)
            };
            let twin = twin(n.checked_sub(1)) || twin(Some(n + 1));
            let files = std::iter::once(media).chain(right);
            let folders = files.filter_map(|m| m.parent());
            let mut folders = folders
                .map(|f| f.display().to_string())
                .filter(|f| !f.is_empty())
                .collect::<Vec<_>>();
            folders.dedup();
            match (twin && !folders.is_empty()).then(|| folders.join(" + ")) {
                Some(folders) => format!("{name} ({folders})"),
                None => name.clone(),
            }
        };
        let sought = self.board.sought.as_ref();
        let is_sought = |n: usize| sought.is_some_and(|s| s.0 == names[n].0);
        let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        if sought.is_some_and(|s| s.1)
            && let Some(n) = (0..names.len()).find(|n| is_sought(*n))
        {
            area = area.vertical_scroll_offset(n as f32 * 16.);
        }
        // Which rows are seen goes by this too.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.);
        area.show_rows(ui, 16., names.len(), |ui, seen| {
            for n in seen {
                let (spot, clip) = names[n].1;
                let name = &label(n);
                let on = is_sought(n) || spot.is_some() && self.selection == spot;
                let (r, press) = row(ui, n, on);
                let icon = Rect::from_min_size(r.min, vec2(18., r.height()));
                let ink = spot.map_or(LABEL, |(i, j)| clip_color(doc, i, j));
                icons::mark(ui, icon, "track-audio", ink);
                let place = Rect::from_min_max(r.min + vec2(20., 0.), r.max);
                fitted(ui, place, 11., C::WHITE, name);
                press.widget_info(|| {
                    egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, name)
                });
                if press.clicked() {
                    go = Some((spot, clip.start, row_of(clip)));
                }
                if press.drag_started() {
                    held = Some(whole(doc, spot, clip));
                }
            }
        });
        ui.spacing_mut().item_spacing.y = gap;
        if held.is_some() {
            self.held_clip = held;
        }
        if let Some((_, first)) = &mut self.board.sought {
            *first = false;
        }
        if let Some((None, _, row)) = &go {
            self.picked();
            self.selection = None;
            self.board.sought = Some((row.clone(), false));
            self.status = LOOSE.into();
        }
        if let Some((Some((i, j)), start, _)) = go {
            if self.doc.as_ref().is_some_and(|d| board::seen(d, i)) {
                self.picked();
                self.pick_clip(i, j);
                self.reveal = Some(i);
            } else {
                self.status = "This clip is on a hidden track".into();
            }
            self.action(Action::Seek(start));
        }
    }
}
impl Studio {
    /// Shows where a clip from the Clip List lands, and puts it there when it is
    /// let go. `rows` are the places of the tracks, and `at` is where the mouse
    /// is, or was when it let go. `to` says that in time, also on screen, and how
    /// wide a sample is.
    pub(super) fn drop_clip(
        &mut self,
        ui: &egui::Ui,
        lanes: Rect,
        rows: &[(usize, Rect)],
        at: egui::Pos2,
        to: (f32, u64, f64),
    ) {
        if tools::escaped(ui.ctx()) {
            self.held_clip = None;
        }
        let Some(clip) = &self.held_clip else { return };
        let at = Some(at).filter(|p| lanes.contains(*p));
        let row = at.and_then(|p| rows.iter().find(|(_, r)| r.y_range().contains(p.y)));
        // `settle_drag` forgets a clip that is let go anywhere else.
        let Some((track, row)) = row else { return };
        let (track, shuffle) = (*track, self.mode == tools::Mode::Shuffle);
        let lands = self.doc.as_ref();
        let lands = lands.map_or(to.1, |d| d.landing(track, to.1, shuffle));
        let left = to.0 + ((lands as f64 - to.1 as f64) * to.2) as f32;
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let width = (clip.frames as f64 * to.2) as f32;
        let ghost = Rect::from_min_size(pos2(left, row.top()), vec2(width, row.height()));
        let p = ui.painter().with_clip_rect(lanes);
        let edge = Stroke::new(2_f32, C::WHITE);
        p.rect_stroke(ghost, 0., edge, egui::StrokeKind::Inside);
        if ui.input(|i| zooming::released(i).is_none()) {
            return;
        }
        let how = (shuffle, !self.editing.apart);
        let Some(clip) = self.held_clip.take() else {
            return;
        };
        let done = format!("Placed {}", title(&clip));
        let done = self.rework(&done, |doc, path, _| {
            doc.lay_clip(path, &clip, track, to.1, how)?;
            Ok([track].into())
        });
        if let Err(e) = done {
            self.status = format!("Error · {e}");
        }
    }
    /// A clip from the Clip List is let go wherever the button comes up, also
    /// where no track could take it.
    pub(super) fn settle_drag(&mut self, ctx: &egui::Context) {
        let held = ctx.input(|i| i.pointer.primary_down() && zooming::released(i).is_none());
        if !held || self.view != mix::View::Edit {
            self.held_clip = None;
        }
    }
    /// Says which files are out of order that only the Clip List uses.
    pub(super) fn tell_loose(&mut self) {
        let Some(doc) = &self.doc else { return };
        let bad = doc.check_loose(&self.path);
        if !bad.is_empty() {
            self.status = format!("{} · Clip List: {}", self.status, bad.join(", "));
        }
    }
}
pub(super) const LOOSE: &str = "Drag this clip onto an audio track";
/// What tells the rows of the Clip List apart: the name and the recordings.
pub(super) type Row = (String, std::path::PathBuf, Option<std::path::PathBuf>);
pub(super) fn row_of(clip: &brotools_engine::Clip) -> Row {
    let right = clip.right.as_ref().map(|r| r.media.clone());
    (title(clip), clip.media.clone(), right)
}
/// What a row of the Clip List stands for, which is on a track at `spot`. Where
/// each side of a linked pair plays its own channel of one recording, that is
/// both of them.
pub(super) fn whole(
    doc: &brotools_engine::Session,
    spot: Option<(usize, usize)>,
    clip: &brotools_engine::Clip,
) -> brotools_engine::Clip {
    let mut out = clip.clone();
    let Some((i, _)) = spot else { return out };
    let mut others = doc.linked([i]).into_iter().filter(|t| *t != i);
    let twin = |c: &brotools_engine::Clip| {
        (&c.media, c.start, c.offset, c.frames)
            == (&clip.media, clip.start, clip.offset, clip.frames)
            && c.props.channel.is_some()
            && c.props.channel != clip.props.channel
    };
    if clip.props.channel.is_some() && others.any(|t| doc.tracks[t].clips.iter().any(twin)) {
        out.props.channel = None;
    }
    out
}
/// A clip's own name, or that of its recording, or of both when each side has
/// its own.
pub(super) fn title(clip: &brotools_engine::Clip) -> String {
    if let Some(name) = &clip.props.name {
        return name.clone();
    }
    let stem = |p: &std::path::Path| {
        let name = p.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let left = stem(&clip.media);
    let Some(right) = clip.right.as_ref().map(|r| stem(&r.media)) else {
        return left;
    };
    match (left.strip_suffix(".L"), right.strip_suffix(".R")) {
        (Some(l), Some(r)) if l == r => format!("{l} (Stereo)"),
        _ if left == right => left,
        _ => format!("{left} + {right}"),
    }
}
#[test]
fn both_recordings_of_a_clip_name_it() {
    let named = |left: &str, right: Option<&str>| {
        let side = |r: &str| serde_json::json!({ "media": r });
        let clip = serde_json::json!({"media": left, "right": right.map(side),
            "start": 0, "offset": 0, "frames": 1, "gain": 1.});
        title(&serde_json::from_value(clip).unwrap())
    };
    assert_eq!(named("a/Vox.L.wav", Some("a/Vox.R.wav")), "Vox (Stereo)");
    assert_eq!(named("L.wav", Some("R1.wav")), "L + R1");
    assert_eq!(named("Vox.L.wav", None), "Vox.L");
}
pub(super) fn list_head(ui: &mut egui::Ui, name: &str) -> Rect {
    let size = vec2(ui.available_width(), 20.);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(r, 0., FACE);
    text(
        ui,
        r.left_center() + vec2(5., 0.),
        Align2::LEFT_CENTER,
        10.,
        HEAD,
        name,
    );
    r
}
pub(super) fn row(ui: &mut egui::Ui, n: impl std::hash::Hash, on: bool) -> (Rect, egui::Response) {
    let size = vec2(ui.available_width(), 16.);
    let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let press = ui.interact(r, ui.id().with(("row", n)), egui::Sense::click_and_drag());
    if on {
        ui.painter().rect_filled(r, 0., PICKED);
    }
    (r, press)
}
/// A clip's own colour, or that of its track.
pub(super) fn clip_color(doc: &Session, i: usize, j: usize) -> C {
    let clip = doc.tracks.get(i).and_then(|t| t.sounding().get(j));
    let own = clip.and_then(|c| c.props.color);
    own.map_or_else(|| color(doc, i), palette::paint)
}
/// Colours by kind of track, a little apart from their neighbours.
pub(super) fn color(doc: &Session, i: usize) -> C {
    const AUDIO: [C; 4] = [
        C::from_rgb(91, 141, 196),
        C::from_rgb(86, 160, 170),
        C::from_rgb(112, 124, 200),
        C::from_rgb(92, 168, 138),
    ];
    if let Some(chosen) = doc.tracks.get(i).and_then(|t| t.props.color) {
        return palette::paint(chosen);
    }
    match doc.tracks.get(i).map(art) {
        Some("track-aux") => C::from_rgb(110, 160, 84),
        Some("track-instrument") => C::from_rgb(168, 112, 190),
        Some("track-folder" | "track-routing-folder") => C::from_rgb(184, 156, 92),
        Some("track-vca") => C::from_rgb(196, 104, 104),
        _ => AUDIO[i % AUDIO.len()],
    }
}
