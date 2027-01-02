//! What stands to the left of every track, and the lists at the window's sides.
use super::*;
use brotools_engine::{
    AutomationMode, ClipCoding, Kind, Pan, Part, Timebase, Track, TrackCoding,
    plugins::{Insert, spec},
};
use skin::*;

/// Which parts of the Edit window are open.
pub(super) struct Show {
    pub midi_properties: bool,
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
    pub feet: bool,
    pub samples: bool,
    pub tempo: bool,
    pub keys: bool,
    pub chords: bool,
    pub meter: bool,
    pub markers: bool,
    pub ruler_lines: bool,
    pub folder_lines: bool,
    pub tracks: bool,
    pub clips: bool,
}
fn property_rows(slots: usize, active: [bool; 5], manual: Option<[usize; 5]>) -> [usize; 5] {
    let mut order = [0, 1, 2, 3, 4];
    if slots < 5 {
        if let Some(manual) = manual {
            return manual;
        }
        order.sort_by_key(|&n| !active[n]);
    }
    order
}

#[test]
fn compact_rows_can_show_inactive_properties_without_changing_the_track() {
    let active = [false, true, false, true, false];
    let automatic = property_rows(2, active, None);
    assert_eq!(automatic, [1, 3, 0, 2, 4]);
    let mut manual = automatic;
    manual.swap(0, 4);
    assert_eq!(property_rows(1, active, Some(manual))[0], 4);
    assert_eq!(property_rows(2, [false; 5], Some(manual)), [4, 3, 0, 2, 1]);
    assert_eq!(property_rows(5, active, Some(manual)), [0, 1, 2, 3, 4]);
}

impl Default for Show {
    fn default() -> Self {
        Self {
            midi_properties: false,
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
            feet: false,
            samples: false,
            tempo: true,
            keys: false,
            chords: false,
            meter: true,
            markers: true,
            ruler_lines: false,
            folder_lines: false,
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
/// The next height of the menu, or the one below.
pub(super) fn stepped(high: f32, up: bool) -> f32 {
    let mut all = HEIGHTS.iter().map(|h| h.1);
    match up {
        true => all.find(|h| *h > high),
        false => all.rfind(|h| *h < high),
    }
    .unwrap_or(high)
}

pub(super) const PROPERTIES: f32 = 112.;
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
            + f32::from(u8::from(self.midi_properties)) * PROPERTIES
    }
    pub fn rulers(&self) -> f32 {
        let all = [
            self.bars,
            self.minutes,
            self.timecode,
            self.feet,
            self.samples,
            self.tempo,
            self.keys,
            self.chords,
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
    /// Bypasses this insert and all below it, or has them back, here or on every track.
    BypassFrom {
        slot: usize,
        every: bool,
        on: bool,
    },
    /// A hand is on the fader, which may not move yet.
    Touch(riding::What),
    Automation(AutomationMode),
    ReleasePreview,
    /// Trim mode beside the automation mode.
    Trim(bool),
    /// Whether the modes leave the output or a send alone.
    Safe(Part, bool),
    Solo(solo::Press),
    Arm(arm::Press),
    Source(arm::Choice),
    /// Its MIDI output or program.
    Outlets(midi_out::Change),
    /// What the track does about its delay.
    Delay(brotools_engine::DelayProps),
    /// Its offset as it is dragged or typed in this field.
    Offset(f64, egui::Id),
    MuteAll(bool),
    Wire(mix::Wire),
    Rack(usize),
    /// A plug-in window beside the others.
    Another(usize),
    Panner(brotools_engine::WideStrips, Option<usize>),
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
    Dock,
    Properties(brotools_engine::MidiProperties),
    PropertiesWindow,
    Score,
    Curve,
    /// The kind of Elastic Audio of the track, and whether warp markers show.
    Elastic(Option<brotools_engine::Elastic>),
    /// What it stretches is made while it plays.
    RealTime(bool),
    Warps(bool),
    Analysis(bool),
    /// Whether the track goes by samples or by ticks, with its edit group.
    Timebase(Timebase),
    /// Shows a control on the track itself, or its clips alone again.
    View(Option<riding::What>),
    Suspend(riding::What, egui::Modifiers),
    PlugAutomation,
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
    pub momentary: bool,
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
    /// The control that it shows over its clips.
    pub view: Option<riding::What>,
    /// It shows its warp markers.
    pub warps: bool,
    pub analysis: bool,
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
    super::skin::describe(&press, || {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, id)
    });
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
/// The name of a track. Where there is no room for all of a take, its number stays and
/// the name of the track is cut. What fits is kept under `id` until the name or the
/// width is another one.
fn fitted_name(ui: &egui::Ui, id: egui::Id, at: Rect, ink: C, name: &str) {
    type Short = Arc<(String, [f32; 2], String)>;
    if !ui.is_rect_visible(at) {
        return;
    }
    let letters = name.chars().collect::<Vec<_>>();
    let Some(sign) = letters.iter().rposition(|c| *c == '·') else {
        return fitted(ui, at, 11., ink, name);
    };
    let id = id.with("short");
    let room = [at.width(), ui.ctx().pixels_per_point()];
    let kept = ui.data(|d| d.get_temp::<Short>(id));
    if let Some(kept) = kept.filter(|k| k.0 == name && k.1 == room) {
        return fitted(ui, at, 11., ink, &kept.2);
    }
    let wide = |text: &str| {
        let font = FontId::proportional(11.);
        let galley = ui.painter().layout_no_wrap(text.into(), font, ink);
        galley.size().x <= at.width()
    };
    let word = letters.iter().rposition(|c| *c == ' ').unwrap_or(sign);
    let short = |from: usize| {
        let stays = (from + 1..letters.len()).filter(|n| letters[*n] != ' ');
        clip_list::shortened(name, &stays.collect::<Vec<_>>(), &wide)
    };
    let whole = Some(short(sign)).filter(|s| wide(s));
    let short = whole.unwrap_or_else(|| short(word));
    fitted(ui, at, 11., ink, &short);
    ui.data_mut(|d| d.insert_temp::<Short>(id, Arc::new((name.into(), room, short))));
}
/// Text cut to its place, never spilling into the next control.
pub(super) fn fitted(ui: &egui::Ui, at: Rect, size: f32, color: C, value: &str) {
    fitted_label(ui, at, size, color, value, false);
}
pub(super) fn fitted_label(
    ui: &egui::Ui,
    at: Rect,
    size: f32,
    color: C,
    value: &str,
    italic: bool,
) {
    let mut job =
        egui::text::LayoutJob::simple_singleline(value.into(), FontId::proportional(size), color);
    for section in &mut job.sections {
        section.format.italics = italic;
    }
    job.wrap = egui::text::TextWrapping::truncate_at_width(at.width());
    let p = ui.painter();
    let galley = p.layout_job(job);
    p.galley(
        pos2(at.left(), at.center().y - galley.size().y / 2.),
        galley,
        color,
    );
}

fn timebases(ui: &mut egui::Ui, now: Timebase) -> Option<Ask> {
    let all = [(Timebase::Samples, "Samples"), (Timebase::Ticks, "Ticks")];
    let mut ask = None;
    for (to, name) in all {
        if skin::radio(ui, now == to, name).clicked() {
            ask = Some(Ask::Timebase(to));
            ui.close();
        }
    }
    ask
}
pub(super) fn art(track: &Track) -> &'static str {
    match track.kind() {
        Kind::Audio => "track-audio",
        Kind::Auxiliary => "track-aux",
        Kind::Instrument => "track-instrument",
        Kind::Folder => "track-folder",
        Kind::RoutingFolder => "track-routing-folder",
        Kind::Vca => "track-vca",
        Kind::Master => "track-master",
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
    // It has no sends, no pan and no buttons.
    let plain = sounds && kind != Kind::Master;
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
        ui.menu_button("Track Timebase", |ui| {
            ask = timebases(ui, look.doc.timebase(look.track)).or(ask.take());
        });
        if track.midi.is_some() && ui.button("Open in MIDI Editor").clicked() {
            ask = Some(Ask::Roll);
        }
        if track.midi.is_some() && ui.button("Open in Docked MIDI Editor").clicked() {
            ask = Some(Ask::Dock);
        }
        if track.midi.is_some() && ui.button("Open in Score Editor").clicked() {
            ask = Some(Ask::Score);
        }
    });
    let audio = kind == Kind::Audio;
    let place = at(
        if low { 4. } else { 1. },
        if low { 74. } else { 113. },
        line,
        12.,
    );
    if kind == Kind::Instrument && track.origin.is_some() && track.props.folder.is_none() {
        let press = faced(ui, place, "Instrument Playlists", "", false, None);
        icons::mark(ui, place, "dropdown-small", LABEL);
        if press.clicked() {
            ask = Some(Ask::Track(board::Do::Playlist(playlists::Act::Instrument)));
        }
    }
    if audio {
        // Blue once there are several.
        let several = look.doc.playlists(look.track).len() > 1;
        let face = several.then_some(PICKED);
        let press = faced(ui, place, "Playlists", "", several, face);
        icons::mark(ui, place, "dropdown-small", LABEL);
        super::window::choices(&press, |ui| {
            if let Some(what) = playlists::menu(ui, look.doc, look.track) {
                ask = Some(Ask::Track(what));
            }
            let lanes = look.doc.playlists(look.track);
            if !lanes.is_empty() {
                ui.separator();
            }
            if ui.button("Duplicate as muted take").clicked() {
                ask = Some(Ask::Take(Action::DuplicateTake));
            }
            if let Some(take) = track.take {
                let mut others = lanes.iter().filter(|l| l.lane != look.track);
                let several = take.lane != 0 || others.any(|l| !l.aside);
                if several && ui.button("Play this take only").clicked() {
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
        false if kind == Kind::Vca => [none, button(1.), button(2.), button(3.)],
        false if !sounds || track.props.folder.is_some() => [none, none, button(2.), button(3.)],
        false => [0., 1., 2., 3.].map(button),
    };
    ask = switches(
        ui,
        places,
        track,
        (look.solo, look.safe, look.momentary),
        look.arm,
    )
    .or(ask);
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
            None => ("no automation", None),
        };
        let place = at(40., 17., 17., 105.);
        let shown = look
            .view
            .map(|what| what.name(&look.doc.tracks[look.track]));
        let press = field(ui, place, "Track View", "", true);
        if press.clicked()
            && start::exact(
                window::click_keys(&press),
                egui::Modifiers::COMMAND | egui::Modifiers::ALT | start::START,
            )
        {
            return Some(Ask::PlugAutomation);
        }
        let room = Rect::from_min_max(place.min, place.max - vec2(12., 0.));
        let label = shown.as_deref().unwrap_or(name);
        let suspended = look.view.is_some_and(|what| what.suspended(track));
        fitted_label(
            ui,
            room.shrink2(vec2(4., 0.)),
            10.,
            C::WHITE,
            label,
            suspended,
        );
        if let Some(what) = look.view
            && press.clicked()
            && window::click_keys(&press).command
        {
            return Some(Ask::Suspend(what, window::click_keys(&press)));
        }
        icons::mark(ui, at(40., 110., 17., 10.), "dropdown", LABEL);
        window::choices(&press, |ui| {
            if let Some(other) = other
                && ui.button(other).clicked()
            {
                ask = Some(Ask::Roll);
            }
            if ui.selectable_label(look.view.is_none(), name).clicked() {
                ask = Some(Ask::View(None));
            }
            ui.separator();
            let own = &look.doc.tracks[look.track];
            for what in riding::What::lanes(own) {
                let on = look.view == Some(what);
                let name = egui::RichText::new(what.name(own));
                let name = if what.suspended(own) {
                    name.italics()
                } else {
                    name
                };
                if ui.selectable_label(on, name).clicked() {
                    ask = Some(Ask::View(Some(what)));
                }
            }
            ui.separator();
            if audio {
                let mut analysis = look.analysis;
                if ui
                    .add_enabled(
                        own.props.elastic.is_some(),
                        egui::Checkbox::new(&mut analysis, "Analysis"),
                    )
                    .clicked()
                {
                    ask = Some(Ask::Analysis(analysis));
                }
                let mut on = look.warps && !look.analysis;
                let button = egui::Checkbox::new(&mut on, "Warp");
                if ui
                    .add_enabled(own.props.elastic.is_some(), button)
                    .clicked()
                {
                    ask = Some(Ask::Warps(on));
                }
                ui.menu_button("Elastic Audio", |ui| {
                    let kinds = brotools_engine::Elastic::ALL.map(|(how, name)| (Some(how), name));
                    for (how, name) in [(None, "None")].into_iter().chain(kinds) {
                        if skin::radio(ui, own.props.elastic == how, name).clicked() {
                            ask = Some(Ask::Elastic(how));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if own.props.elastic.is_none() {
                        ui.disable();
                    }
                    for (on, name) in [
                        (true, "Real-Time Processing"),
                        (false, "Rendered Processing"),
                    ] {
                        let chosen = own.props.elastic.is_some() && own.props.real_time == on;
                        if skin::radio(ui, chosen, name).clicked() {
                            ask = Some(Ask::RealTime(on));
                            ui.close();
                        }
                    }
                });
                ui.separator();
            }
            if ui.button("Volume automation…").clicked() {
                ask = Some(Ask::Curve);
            }
        });
    }
    if high >= 90. && kind != Kind::Folder {
        let place = at(58., 17., 17., 13.);
        ask = freeze::button(ui, place, look.doc, look.track).or(ask);
        ask = automated(ui, at(58., 63., 17., 59.), track, Some(Part::Output)).or(ask);
        let place = at(76., 17., 17., 13.);
        let now = look.doc.timebase(look.track);
        let (word, art) = match now {
            Timebase::Ticks => ("Ticks", "timebase-ticks"),
            Timebase::Samples => ("Samples", "timebase-samples"),
        };
        let press = ui.interact(place, ui.id().with("timebase"), egui::Sense::click());
        let press = press.on_hover_text(format!("Track Timebase: {word}"));
        super::window::choices(&press, |ui| ask = timebases(ui, now).or(ask.take()));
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
            if plain {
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
    if look.show.midi_properties {
        if track.midi.is_some() && high >= 14. {
            let mut controls = track.props.midi_properties.clone();
            let grid = if controls.groove.is_some() {
                "Groove".into()
            } else if controls.grid == 0 {
                "Off".into()
            } else {
                format!("1/{}", controls.grid)
            };
            let rows = [
                (
                    controls.grid != 0 || controls.groove.is_some(),
                    format!("Quantize {grid}"),
                ),
                (
                    controls.duration != 100
                        || controls.length_mode != brotools_engine::MidiLength::Scale
                        || controls.minimum_ticks.is_some()
                        || controls.maximum_ticks.is_some(),
                    if controls.length_mode == brotools_engine::MidiLength::Scale {
                        format!("Duration {}%", controls.duration)
                    } else {
                        format!("{} {}", controls.length_mode.label(), controls.length_ticks)
                    },
                ),
                controls.delay_ms.map_or_else(
                    || (controls.delay != 0, format!("Delay {:+}", controls.delay)),
                    |ms| (ms != 0, format!("Delay {ms:+} ms")),
                ),
                (
                    controls.velocity != 0 || !controls.dynamics.plain(),
                    format!("Velocity {:+}", controls.velocity),
                ),
                (
                    controls.transpose != 0 || controls.pitch != brotools_engine::MidiPitch::By,
                    match controls.pitch {
                        brotools_engine::MidiPitch::By => format!("Pitch {:+}", controls.transpose),
                        brotools_engine::MidiPitch::To(note) => format!("To {note}"),
                        brotools_engine::MidiPitch::InKey(steps) => format!("In key {steps:+}"),
                    },
                ),
            ];
            let key = ui
                .id()
                .with(("compact properties", look.track, track.origin, &track.name));
            let manual = ui.data(|d| d.get_temp::<[usize; 5]>(key));
            let order = property_rows(slots, rows.each_ref().map(|row| row.0), manual);
            for (index, property) in order.into_iter().take(slots.max(1)).enumerate() {
                let (active, label) = &rows[property];
                let place = at(
                    2. + 18. * index as f32,
                    x + 3.,
                    17_f32.min(high - 3.),
                    PROPERTIES - 6.,
                );
                let press = ui.interact(
                    place,
                    ui.id().with(("midi properties", look.track, index)),
                    egui::Sense::click(),
                );
                ui.painter().rect_filled(place, 2., WELL);
                ui.painter().text(
                    place.center(),
                    Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(10.),
                    if *active { egui::Color32::WHITE } else { LABEL },
                );
                let press = press.on_hover_text("Track MIDI Real-Time Properties");
                window::choices(&press, |ui| {
                    if slots < 5 {
                        ui.label("Show in this row");
                        ui.horizontal_wrapped(|ui| {
                            for (n, word) in ["Quantize", "Duration", "Delay", "Velocity", "Pitch"]
                                .into_iter()
                                .enumerate()
                            {
                                if ui.selectable_label(property == n, word).clicked() {
                                    let mut preferred = order;
                                    if let Some(other) = preferred.iter().position(|&p| p == n) {
                                        preferred.swap(index, other);
                                        ui.data_mut(|d| d.insert_temp(key, preferred));
                                    }
                                    ui.close();
                                }
                            }
                            if ui.selectable_label(manual.is_none(), "Automatic").clicked() {
                                ui.data_mut(|d| d.remove::<[usize; 5]>(key));
                                ui.close();
                            }
                        });
                        ui.separator();
                    }
                    ui.strong("Track properties");
                    ui.add_enabled_ui(track.frozen.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Quantize");
                            for grid in [0, 1, 2, 4, 8, 16, 32, 64] {
                                let name = if grid == 0 {
                                    "Off".to_owned()
                                } else {
                                    format!("1/{grid}")
                                };
                                if ui
                                    .selectable_label(
                                        controls.groove.is_none() && controls.grid == grid,
                                        name,
                                    )
                                    .clicked()
                                {
                                    controls.grid = grid;
                                    controls.groove = None;
                                }
                            }
                        });
                        midi_properties::duration(ui, &mut controls);
                        midi_properties::delay(ui, &mut controls);
                        ui.add(
                            egui::Slider::new(&mut controls.velocity, -127..=127).text("Velocity"),
                        );
                        midi_properties::pitch(ui, &mut controls);
                        if ui.button("Clear track settings").clicked() {
                            controls = Default::default();
                        }
                    });
                    if ui.button("Open Real-Time Properties").clicked() {
                        ask = Some(Ask::PropertiesWindow);
                        ui.close();
                    }
                });
            }
            if controls != track.props.midi_properties {
                ask = Some(Ask::Properties(controls));
            }
        }
        x += PROPERTIES;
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
        if slots > 0 && plain {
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
    fitted_name(ui, press.id, place.shrink2(vec2(4., 0.)), ink, &track.name);
    press.on_hover_text(&track.name)
}
/// The automation mode. With `safe` its menu also has Automation Safe for that.
pub(super) fn automated(
    ui: &mut egui::Ui,
    place: Rect,
    track: &Track,
    safe: Option<Part>,
) -> Option<Ask> {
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
    if track.props.automation.trim {
        let line = Stroke::new(1.5_f32, YELLOW);
        let inside = egui::StrokeKind::Inside;
        ui.painter().rect_stroke(place, 2., line, inside);
    }
    if press.clicked() && window::click_keys(&press).command {
        return Some(Ask::ReleasePreview);
    }
    let mut ask = None;
    window::choices(&press, |ui| {
        for (choice, name) in AutomationMode::ALL {
            if ui.selectable_label(choice == mode, name).clicked() {
                ask = Some(Ask::Automation(choice));
            }
        }
        ui.separator();
        let trim = track.props.automation.trim;
        let help = "Moves of the volume and of send levels change what is written already";
        let press = ui.selectable_label(trim, "trim").on_hover_text(help);
        if press.clicked() {
            ask = Some(Ask::Trim(!trim));
        }
        if let Some(part) = safe {
            let on = track.is_safe(part);
            let press = ui.selectable_label(on, "Automation Safe");
            let help = "No mode writes the volume, the pan or the mute of this track";
            if press.on_hover_text(help).clicked() {
                ask = Some(Ask::Safe(part, !on));
            }
        }
    });
    ask
}
/// Record, input, solo and mute, in this order. Places may be left empty.
pub(super) fn switches(
    ui: &mut egui::Ui,
    [record, input, solo_at, mute]: [Rect; 4],
    track: &Track,
    (soloed, safe, momentary): (bool, bool, bool),
    lamp: arm::Lamp,
) -> Option<Ask> {
    let mut ask = None;
    if track.is_master() {
        return ask;
    }
    let label = |ui: &egui::Ui, at: Rect, ink: C, name: &str| {
        text(ui, at.center(), Align2::CENTER_CENTER, 11., ink, name);
    };
    if record.is_positive() || input.is_positive() {
        ask = arm::buttons(ui, [record, input], track, lamp).map(Ask::Arm);
    }
    let yellow = C::from_rgb(232, 196, 60);
    let safely = ui.ctx().format_modifiers(egui::Modifiers::COMMAND);
    let all = ui.ctx().format_modifiers(egui::Modifiers::ALT);
    let help = format!(
        "Solo · {safely}-click keeps the track audible, or shows the level of the AFL/PFL path, {all}-click solos all"
    );
    let press = key(ui, solo_at, Key::new("Solo", &help).lit(soloed, yellow));
    let ink = match (soloed, safe) {
        (true, _) => C::BLACK,
        // Safe tracks wear a faint button.
        (_, true) => LABEL.gamma_multiply(0.4),
        _ => LABEL,
    };
    label(ui, solo_at, ink, "S");
    let down = press.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed());
    if momentary && down && !ui.input(|i| i.modifiers.command) {
        ask = Some(Ask::Solo(solo::Press::Hold(ui.input(|i| i.modifiers.alt))));
    } else if press.clicked() && (!momentary || window::click_keys(&press).command) {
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
    if let Some(view) = reveal_control(&press, track, riding::What::Mute) {
        return Some(view);
    }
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
                    if let Some(id) = plugins::families(ui, None) {
                        ask = Some(Ask::Wire(mix::Wire::Insert(usize::MAX, id)));
                    }
                    if let Some(new) =
                        hosts::menu(ui, track.kind() == brotools_engine::Kind::Instrument)
                    {
                        ask = Some(Ask::Wire(mix::Wire::Found(usize::MAX, Box::new(new))));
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
    let there = spec(&now.plugin).is_some() || now.foreign.is_some();
    let lit = !now.bypass && there;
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
        ask = Some(if start::is_held(held) && !held.command {
            Ask::BypassFrom {
                slot: n,
                every: held.alt,
                on: !now.bypass,
            }
        } else if held.command {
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
        if press.clicked() && start::is_held(held) && !held.command {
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
            if track.can_anchor()
                && let Some(&path) = paths.wide.get(&now.bus)
                && ui.button("Open Panner…").clicked()
            {
                ask = Some(Ask::Panner(path, Some(n)));
                ui.close();
            }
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
    if let Some(master) = &track.routing.master {
        let now = &master.path;
        let press = field(ui, place, "Output", now.name(), true);
        egui::Popup::menu(&press).show(|ui| {
            let to = paths.master_menu(ui, track, now);
            if let Some(to) = to.filter(|to| to != now) {
                ask = Some(Ask::Wire(mix::Wire::Path(usize::MAX, to)));
            }
        });
        return ask;
    }
    let now = track.routing.output.as_deref().unwrap_or("Master");
    let press = field(ui, place, "Output", now, true);
    let notes = track.props.outlets.iter();
    let notes = notes.map(|o| format!("MIDI to {} · {}", o.port, o.channel + 1));
    let notes = notes.collect::<Vec<_>>().join("\n");
    let press = match notes.is_empty() {
        true => press,
        false => press.on_hover_text(notes),
    };
    egui::Popup::menu(&press).show(|ui| {
        if track.midi.is_some() {
            ask = midi_out::menu(ui, track).map(Ask::Outlets);
            ui.separator();
        }
        let now = &track.routing.output;
        if track.can_anchor()
            && let Some(&path) = now.as_ref().and_then(|name| paths.wide.get(name))
            && ui.button("Open Panner…").clicked()
        {
            ask = Some(Ask::Panner(path, None));
            ui.close();
        }
        let to = paths.menu(ui, track, Some(now.as_deref()), true);
        if let Some(to) = to.filter(|to| to != now) {
            ask = Some(Ask::Wire(mix::Wire::Output(usize::MAX, to)));
        }
    });
    ask
}
pub(super) fn reveal_control(
    press: &egui::Response,
    track: &Track,
    what: riding::What,
) -> Option<Ask> {
    if press.clicked()
        && start::exact(
            window::click_keys(press),
            egui::Modifiers::COMMAND | start::START,
        )
        && what.has_lane(track)
    {
        press.ctx.memory_mut(|m| m.surrender_focus(press.id));
        return Some(Ask::View(Some(what)));
    }
    None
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
    let whole_strip = track.props.vca.is_none() && !track.is_master();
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
    // Control and Start show the automation of a control.
    let mut shows = None;
    let mut show = |press: &egui::Response, what: riding::What| {
        shows = reveal_control(press, track, what).or(shows.take());
    };
    ui.scope(|ui| {
        numbers(ui);
        let press = ui.put(row(0.), mix::decibel_field(&mut gain));
        show(&press, riding::What::Volume);
        press.on_hover_text("Volume");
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
        let press = ui.put(left, pan_field(&mut sides.left));
        show(&press, riding::What::Pan(brotools_engine::PanSide::Left));
        press.on_hover_text("Pan");
        if let Some(right) = &mut sides.right {
            let place = left.translate(vec2(half.x, 0.));
            let press = ui.put(place, pan_field(right));
            show(&press, riding::What::Pan(brotools_engine::PanSide::Right));
            press.on_hover_text("Right pan");
        }
        if pan.is_none() {
            balance = split.left;
        }
    });
    if shows.is_some() {
        return shows;
    }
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
        let pane = egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for i in doc.rows() {
                    let t = &doc.tracks[i];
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
                    fitted_name(ui, press.id, name, ink(C::WHITE), &t.name);
                    press.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &t.name)
                    });
                    if let Some(ask) = named(&press, t, &folders) {
                        asked = Some((i, ask));
                    }
                }
            });
        let area = pane.inner_rect;
        let top = rows.last().map_or(area.top(), |(_, r)| r.bottom());
        if self.aux_in_space(ui, area, top, "list") {
            return;
        }
        self.drop_tracks(ui, view, &rows, false);
        self.drop_on_list(ui, view);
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
/// A clip's own colour, or the one that the session gives to such clips.
pub(super) fn clip_color(doc: &Session, i: usize, j: usize) -> C {
    let clip = doc.tracks.get(i).and_then(|t| t.sounding().get(j));
    if let Some(own) = clip.and_then(|c| c.props.color) {
        return palette::paint(own);
    }
    match doc.grouping.coding.clips {
        ClipCoding::None => C::from_gray(190),
        ClipCoding::Tracks => coded(doc, i, TrackCoding::Tracks),
        ClipCoding::Groups => coded(doc, i, TrackCoding::Groups),
        ClipCoding::Track => color(doc, i),
    }
}
/// A track's own colour, or the one that the session gives to such tracks.
pub(super) fn color(doc: &Session, i: usize) -> C {
    match doc.tracks.get(i).and_then(|t| t.props.color) {
        Some(chosen) => palette::paint(chosen),
        None => coded(doc, i, doc.grouping.coding.tracks),
    }
}
fn coded(doc: &Session, i: usize, how: TrackCoding) -> C {
    const PLAIN: C = C::from_gray(128);
    const AUDIO: [C; 4] = [
        C::from_rgb(91, 141, 196),
        C::from_rgb(86, 160, 170),
        C::from_rgb(112, 124, 200),
        C::from_rgb(92, 168, 138),
    ];
    match how {
        TrackCoding::None => return PLAIN,
        TrackCoding::Groups => {
            let own = doc.tracks.get(i).filter(|_| !doc.grouping.suspended);
            let first = own.into_iter().flat_map(|t| &t.props.groups);
            let first = first.copied().find(|&id| id > 0 && doc.group(id).is_some());
            // Neighbours in the alphabet are far apart.
            let hue = |id: u8| (f32::from(id) * 0.618_034).fract();
            return first.map_or(PLAIN, |id| {
                egui::ecolor::Hsva::new(hue(id), 0.5, 0.5, 1.).into()
            });
        }
        TrackCoding::Tracks | TrackCoding::Kind => {}
    }
    // By kind of track, a little apart from their neighbours.
    match doc.tracks.get(i).map(art) {
        Some("track-aux") => C::from_rgb(110, 160, 84),
        Some("track-instrument") => C::from_rgb(168, 112, 190),
        Some("track-folder" | "track-routing-folder") => C::from_rgb(184, 156, 92),
        Some("track-vca") => C::from_rgb(196, 104, 104),
        _ if how == TrackCoding::Kind => AUDIO[0],
        // Playlists that are not showing change no colour of the tracks below.
        _ => AUDIO[doc.rows().take_while(|&n| n < i).count() % AUDIO.len()],
    }
}
