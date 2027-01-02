//! File > Import > Session Data: tracks and rulers of another session. The
//! dialog says what will be different before anything changes.
use super::*;
use brotools_engine::{
    Destination, Fetched, Kind, MainPlaylist, Quality, SessionData, SessionRow, TimeMap, TrackData,
    Watch, Width, discard, file_sha256,
};
use egui::{Key, Modifiers};
use std::collections::BTreeSet;

const SOURCES: [&str; 5] = ["brotools", templates::SUFFIX, "json", "ptx", "ptxt"];
const SIZE: egui::Vec2 = vec2(1066., 1000.);
const LEFT: f32 = 331.;
/// How the list shows where a track goes: a new one, one with exactly this
/// name, and any other.
const NEW: C = C::from_rgb(138, 196, 254);
const SAME: C = C::from_rgb(146, 255, 183);
const OTHER: C = C::from_rgb(255, 191, 117);
const ON_COLOR: C = C::from_rgb(3, 3, 3);
const UNREAD: &str = "PTX session start timecode, meters, key signatures and VCA masters are not read. \
    Groups, folders, comments and colors depend on the mixer data available. \
    Plug-in automation is limited to supported bypass and mapped continuous controls.";

type Job = thread::JoinHandle<std::result::Result<Fetched, String>>;
/// A session file as it was read.
struct Source {
    path: PathBuf,
    digest: String,
    session: Session,
    /// Where the paths of its recordings begin.
    project: PathBuf,
    foreign: bool,
    left_out: Vec<String>,
}
impl Source {
    fn read(path: PathBuf) -> Result<Self> {
        let is = |ext: &&str| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        };
        if !SOURCES.iter().any(is) {
            return Err("choose a Bro Tools or PTX session".into());
        }
        let digest = file_sha256(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let foreign = brotools_session_import::is_foreign(&path);
        let source = if foreign {
            let opened = open_foreign(&path)?;
            let mut left_out = opened.left_out;
            left_out.push(UNREAD.into());
            Self {
                session: opened.session,
                project: opened.project,
                left_out,
                foreign,
                digest,
                path,
            }
        } else {
            Self {
                session: Session::load(&path)?,
                project: path.clone(),
                left_out: vec![],
                foreign,
                digest,
                path,
            }
        };
        match source.is_current() {
            true => Ok(source),
            false => Err("the source session was changed while it was read".into()),
        }
    }
    fn is_current(&self) -> bool {
        file_sha256(&self.path).is_ok_and(|now| now == self.digest)
    }
    fn name(&self) -> String {
        let name = self.path.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
}
/// What was found and copied, and what the import would leave out or change.
struct Ready {
    made: Fetched,
    notes: Vec<String>,
    /// The list was there to be read before a key answers it.
    shown: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum AudioMedia {
    Link,
    Copy,
    Consolidate,
    Force,
}

impl AudioMedia {
    fn label(self) -> &'static str {
        match self {
            Self::Link => "Link to source media (where possible)",
            Self::Copy => "Copy from source media",
            Self::Consolidate => "Consolidate from source media",
            Self::Force => "Force to target session format",
        }
    }
}

pub(super) struct Window {
    source: Source,
    rows: Vec<SessionRow>,
    /// The tracks that are here, and how their rows look.
    tracks: Vec<String>,
    own: Vec<SessionRow>,
    what: SessionData,
    audio: AudioMedia,
    handles_ms: u32,
    quality: Quality,
    /// What became too short at the rate of this session.
    gone: Vec<String>,
    start: String,
    /// Selecting a row does not give it a destination.
    unlink: bool,
    exact: bool,
    picked: BTreeSet<usize>,
    filter: String,
    find: bool,
    markers_tab: bool,
    /// The Track Data to Import dialog, with what it began with.
    choosing: Option<BTreeSet<TrackData>>,
    job: Option<(Job, Arc<Watch>)>,
    ready: Option<Ready>,
    error: String,
}
/// A key that goes down now. One that is still held began something else.
fn struck(ctx: &egui::Context, key: Key) -> bool {
    ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, .. } if *k == key)
        })
    })
}
/// Remove copies that nothing came of. Returns what is wrong if some stay.
fn drop_copies(made: &Fetched) -> String {
    let left = discard(&made.files, "".into()).to_string();
    left.trim_start_matches(". ").to_owned()
}
fn track_names(doc: &Session) -> Vec<String> {
    doc.tracks.iter().map(|t| t.name.clone()).collect()
}
/// A name without what people write differently.
fn loose(name: &str) -> String {
    let letters = name.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}
impl Window {
    fn new(source: Source, doc: &Session, after: Option<usize>) -> Self {
        let rows = source.session.session_rows();
        let what = SessionData {
            to: vec![Destination::None; rows.len()],
            data: TrackData::ALL.into(),
            // Where such a session starts is not known.
            map: match source.foreign {
                true => TimeMap::Relative,
                false => TimeMap::Absolute,
            },
            after,
            ..Default::default()
        };
        Self {
            start: doc.timecode.rate.show(doc.timecode.start),
            tracks: track_names(doc),
            own: doc.session_rows(),
            source,
            rows,
            what,
            audio: AudioMedia::Link,
            handles_ms: 1000,
            quality: Quality::default(),
            gone: vec![],
            unlink: false,
            exact: false,
            picked: BTreeSet::new(),
            filter: String::new(),
            find: false,
            markers_tab: false,
            choosing: None,
            job: None,
            ready: None,
            error: String::new(),
        }
    }
    fn visible(&self) -> Vec<usize> {
        let typed = self.filter.to_lowercase();
        let shown = |r: &SessionRow| r.name.to_lowercase().contains(&typed);
        let all = self.rows.iter().enumerate();
        all.filter(|(_, r)| shown(r)).map(|(n, _)| n).collect()
    }
    /// The rows that the buttons are for, and whether those are selected ones.
    fn meant(&self) -> (Vec<usize>, bool) {
        let mut all = self.visible();
        let some = self.unlink && all.iter().any(|n| self.picked.contains(n));
        if some {
            all.retain(|n| self.picked.contains(n));
        }
        (all, some)
    }
    fn send(&mut self, rows: &[usize], to: Destination) {
        for &n in rows {
            self.what.to[n] = to;
        }
    }
    fn match_tracks(&mut self) {
        let (meant, _) = self.meant();
        let mut taken = self.what.to.iter().enumerate();
        let taken = taken.by_ref().filter(|(n, _)| !meant.contains(n));
        let mut taken = taken.map(|(_, to)| *to).collect::<Vec<_>>();
        let mut left = meant;
        let ways: &[fn(&str, &str) -> bool] = match self.exact {
            true => &[|a, b| a == b],
            false => &[
                |a, b| a == b,
                |a, b| !loose(a).is_empty() && loose(a) == loose(b),
            ],
        };
        for same in ways {
            left.retain(|&n| {
                let row = &self.rows[n];
                let mut own = self.own.iter().enumerate();
                let found = own.find(|(m, to)| {
                    row.fits(to)
                        && same(&row.name, &to.name)
                        && !taken.contains(&Destination::Track(*m))
                });
                let Some((m, _)) = found else { return true };
                self.what.to[n] = Destination::Track(m);
                taken.push(Destination::Track(m));
                false
            });
        }
    }
    /// A folder and everything in it, or the row alone.
    fn family(&self, n: usize) -> Vec<usize> {
        let doc = &self.source.session;
        let inside = self.rows[n].tracks.first().map(|&i| doc.members(i));
        let inside = inside.unwrap_or_default();
        let own = |m: &usize| {
            let mut tracks = self.rows[*m].tracks.iter();
            *m == n || tracks.any(|i| inside.contains(i))
        };
        (0..self.rows.len()).filter(own).collect()
    }
    fn press(&mut self, n: usize, held: Modifiers) {
        let family = self.family(n);
        let next = match self.what.to[n] {
            Destination::None => Destination::New,
            _ => Destination::None,
        };
        let visible = self.visible();
        if held.alt {
            self.send(&visible, Destination::New);
        } else if self.unlink {
            let on = !self.picked.contains(&n);
            for m in family {
                match on {
                    true => self.picked.insert(m),
                    false => self.picked.remove(&m),
                };
            }
        } else if held.command {
            self.send(&visible, Destination::None);
            self.send(&family, Destination::New);
        } else {
            self.send(&family, next);
        }
    }
    /// All of them become new tracks, or none if all have a destination.
    fn toggle_all(&mut self) {
        let all = self.visible();
        if self.unlink {
            let whole = all.iter().all(|n| self.picked.contains(n));
            self.picked = if whole {
                BTreeSet::new()
            } else {
                all.into_iter().collect()
            };
            return;
        }
        let on = all.iter().any(|&n| self.what.to[n] == Destination::None);
        let to = if on {
            Destination::New
        } else {
            Destination::None
        };
        self.send(&all, to);
    }
    fn keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.wants_keyboard_input();
        let pressed = |key, command: bool| {
            let held = ctx.input(|i| window::struck(i, key));
            held.is_some_and(|m| match command {
                true => m.command && !m.alt && !m.shift,
                false => m.is_none() && !typing,
            })
        };
        let any = |keys: &[Key], command: Key| {
            keys.iter().any(|k| pressed(*k, false)) || pressed(command, true)
        };
        if pressed(Key::A, true) {
            self.toggle_all();
        } else if any(&[Key::A, Key::N], Key::N) {
            self.send(&self.meant().0, Destination::New);
        } else if any(&[Key::C, Key::B], Key::B) {
            self.send(&self.meant().0, Destination::None);
        } else if any(&[Key::M], Key::M) {
            self.match_tracks();
        } else if any(&[Key::E], Key::E) {
            self.exact ^= true;
        } else if any(&[Key::U], Key::U) {
            self.unlink ^= true;
            self.picked.clear();
        } else if pressed(Key::F, true) {
            (self.find, self.markers_tab) = (true, false);
        }
    }

    fn options(&mut self, ui: &mut egui::Ui, doc: &Session) {
        cluster(ui, "Session Data", |ui| {
            ui.checkbox(&mut self.what.tempo, "Tempo/Meter Map");
            ui.add_enabled_ui(!self.source.foreign, |ui| {
                ui.checkbox(&mut self.what.saturation, "Mixer Saturation")
                    .on_hover_text("Replace master settings and the bypass and placement on mapped audio tracks");
                ui.checkbox(&mut self.what.harmony, "Key Signature/Chord Map")
                    .on_hover_text(
                        "Replace all key signatures and chord symbols using a MIDI track",
                    );
            });
            ui.checkbox(&mut self.what.memory, "Memory Locations (Non-Markers)");
            ui.checkbox(&mut self.what.windows, "Window Configurations");
            unchecked(ui, "Mic Pre Settings");
            unchecked(ui, "HEAT Master Settings");
        });
        cluster(ui, "Main Playlist Options", |ui| {
            for (to, name) in [
                (MainPlaylist::Replace, "Import - Replace existing playlists"),
                (
                    MainPlaylist::Overlay,
                    "Import - Overlay new on existing playlists",
                ),
                (MainPlaylist::Leave, "Do not import"),
            ] {
                skin::radio_value(ui, &mut self.what.main, to, name);
            }
            ui.horizontal(|ui| {
                ui.label("Track Data to Import:");
                if ui.button("Choose…").clicked() {
                    self.choosing = Some(self.what.data.clone());
                }
            });
        });
        cluster(ui, "Media Options", |ui| {
            ui.label("Audio Media Options:");
            combo(ui, "audio media", self.audio.label()).show_ui(ui, |ui| {
                for choice in [
                    AudioMedia::Link,
                    AudioMedia::Copy,
                    AudioMedia::Consolidate,
                    AudioMedia::Force,
                ] {
                    ui.selectable_value(&mut self.audio, choice, choice.label());
                }
            });
            if self.audio == AudioMedia::Consolidate {
                ui.horizontal(|ui| {
                    ui.label("Handles on each side:");
                    ui.add(
                        egui::DragValue::new(&mut self.handles_ms)
                            .range(0..=60000)
                            .suffix(" ms"),
                    );
                });
            }
        });
        let (from, to) = (self.source.session.sample_rate, doc.sample_rate);
        if from != to {
            cluster(ui, "Sample Rate Conversion Options", |ui| {
                ui.label(format!("Source Sample Rate: {from} Hz"));
                ui.label(format!("Destination Sample Rate: {to} Hz"));
                ui.label("Conversion Quality:");
                rates::quality(ui, &mut self.quality);
                ui.label("The audio is converted into copies. Its source stays as it is.");
            });
        }
        cluster(ui, "Timecode Mapping Options", |ui| {
            let names = [
                "Maintain absolute timecode values",
                "Maintain relative timecode values",
                "Map start timecode to",
            ];
            let now = match self.what.map {
                TimeMap::Absolute => 0,
                TimeMap::Relative => 1,
                TimeMap::Start(_) => 2,
            };
            let start = doc.timecode.start;
            combo(ui, "mapping", names[now]).show_ui(ui, |ui| {
                let absolute = egui::Button::selectable(now == 0, names[0]);
                let absolute = ui.add_enabled(!self.source.foreign, absolute);
                let why = "The start time of a PTX session is not read";
                if absolute.on_disabled_hover_text(why).clicked() {
                    self.what.map = TimeMap::Absolute;
                }
                if ui.selectable_label(now == 1, names[1]).clicked() {
                    self.what.map = TimeMap::Relative;
                }
                if ui.selectable_label(now == 2, names[2]).clicked() && now != 2 {
                    self.what.map = TimeMap::Start(start);
                }
            });
            let on = matches!(self.what.map, TimeMap::Start(_));
            let edit = egui::TextEdit::singleline(&mut self.start).desired_width(85.);
            ui.add_enabled(on, edit);
        });
        cluster(ui, "Source Properties", |ui| self.properties(ui, doc));
    }
    fn properties(&self, ui: &mut egui::Ui, doc: &Session) {
        let (from, hz) = (&self.source.session, self.source.session.sample_rate);
        let start = match self.source.foreign {
            true => "Not read".into(),
            false => format!(
                "{} ({} fps)",
                from.timecode.rate.show(from.timecode.start),
                from.timecode.rate.name()
            ),
        };
        let beats = |doc: &Session| {
            let score = brotools_engine::midi::Score::compile(doc).ok();
            let all = score.map_or(vec![], |s| s.tempos());
            let first = all.first().map_or(120., |t| 60_000_000. / f64::from(t.1));
            match all.len() {
                0 | 1 => format!("{first:.2}"),
                n => format!("{first:.2} and {} changes", n - 1),
            }
        };
        let kind = if self.source.foreign {
            "PTX"
        } else {
            "Bro Tools"
        };
        let mut rows = vec![
            ("Session name:", self.source.name()),
            ("Session type:", format!("{kind} session")),
            ("Start time:", start),
        ];
        if !self.source.foreign {
            let form = session_setup::container(from.container);
            rows.push((
                "Audio bit depth:",
                session_setup::bits(from.bit_depth).into(),
            ));
            rows.push(("Audio file type:", form.into()));
        }
        rows.push(("Sample rate:", format!("{hz} Hz")));
        rows.push(("Tempo:", beats(from)));
        rows.push(("Tempo here:", beats(doc)));
        for (name, value) in rows {
            ui.horizontal(|ui| {
                ui.add_sized([100., 15.], egui::Label::new(name).halign(egui::Align::Min));
                let shown = egui::Label::new(&value).truncate();
                ui.add(shown).on_hover_text(value);
            });
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let search = egui::TextEdit::singleline(&mut self.filter).hint_text("Search");
            let search = ui.add(search.desired_width(ui.available_width() - 8.));
            if std::mem::take(&mut self.find) {
                search.request_focus();
            }
        });
        let (meant, some) = self.meant();
        let which = if some { "Selected" } else { "All" };
        ui.horizontal(|ui| {
            if ui.selectable_label(self.unlink, "Unlink").clicked() {
                self.unlink ^= true;
                self.picked.clear();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.exact, "Exact Match");
                let size = vec2(90., 17.);
                let mut button = |word: &str| {
                    let button = egui::Button::new(format!("{word} {which}"));
                    ui.add(button.min_size(size)).clicked()
                };
                if button("Match") {
                    self.match_tracks();
                }
                if button("Add") {
                    self.send(&meant, Destination::New);
                }
                if button("Clear") {
                    self.send(&meant, Destination::None);
                }
            });
        });
        let half = (ui.available_width() - GUTTER) / 2.;
        head(ui, half);
        let visible = self.visible();
        let held = ui.input(|i| i.modifiers);
        let mut pressed = None;
        let scroll = egui::ScrollArea::vertical().auto_shrink([false; 2]);
        scroll.show_rows(ui, 18., visible.len(), |ui, shown| {
            for &n in &visible[shown] {
                ui.push_id(n, |ui| {
                    ui.horizontal(|ui| {
                        if self.source_row(ui, n, half) {
                            pressed = Some(n);
                        }
                        self.destination(ui, n, half);
                    });
                });
            }
        });
        if let Some(n) = pressed {
            self.press(n, held);
        }
    }
    fn source_row(&self, ui: &mut egui::Ui, n: usize, width: f32) -> bool {
        let row = &self.rows[n];
        let doc = &self.source.session;
        let first = row.tracks.first().copied().unwrap_or(0);
        let track = &doc.tracks[first];
        let (inactive, hidden) = (!doc.is_active(first), !doc.is_shown(first));
        let kind = match (row.kind, row.width) {
            (Kind::Audio, Width::Mono) => "Audio, mono",
            (Kind::Audio, _) => "Audio, stereo",
            (Kind::Auxiliary, _) => "Aux Input",
            (Kind::Instrument, _) => "Instrument",
            (Kind::Folder, _) => "Basic Folder",
            (Kind::RoutingFolder, _) => "Routing Folder",
            (Kind::Vca, _) => "VCA Master",
            (Kind::Master, _) => "Master Fader",
        };
        let indent = "    ".repeat(doc.depth(first));
        let mut text = RichText::new(format!(
            "{indent}{}{}",
            row.name,
            if hidden { " (Hidden)" } else { "" }
        ));
        if inactive {
            text = text.italics();
        }
        if inactive || hidden {
            text = text.color(C::GRAY);
        }
        let (area, press) = ui.allocate_exact_size(vec2(width, 17.), egui::Sense::click());
        if self.unlink && self.picked.contains(&n) {
            ui.painter().rect_filled(area, 0., skin::PICKED);
        } else if press.hovered() {
            ui.painter().rect_filled(area, 0., skin::FACE);
        }
        if let Some([r, g, b]) = track.props.color {
            let mark = Rect::from_min_size(area.min, vec2(3., area.height()));
            ui.painter().rect_filled(mark, 0., C::from_rgb(r, g, b));
        }
        let cut = Some(egui::TextWrapMode::Truncate);
        let text = egui::WidgetText::from(text);
        let text = text.into_galley(ui, cut, width - 12., egui::TextStyle::Body);
        let at = area.left_center() + vec2(8., -text.size().y / 2.);
        ui.painter().galley(at, text, skin::HEAD);
        let more = match row.lanes.len() {
            0 => String::new(),
            _ => " · with alternate playlists".into(),
        };
        press.on_hover_text(format!("{kind}{more}")).clicked()
    }
    fn destination(&mut self, ui: &mut egui::Ui, n: usize, width: f32) {
        let row = &self.rows[n];
        let (name, face) = match self.what.to[n] {
            Destination::None => ("(none)", None),
            Destination::New => ("New Track", Some(NEW)),
            Destination::Track(m) => {
                let name = self.own.get(m).map_or("", |r| &r.name);
                (name, Some(if name == row.name { SAME } else { OTHER }))
            }
        };
        let to = &mut self.what.to[n];
        if let Some(face) = face {
            let looks = &mut ui.visuals_mut().widgets;
            for look in [
                &mut looks.inactive,
                &mut looks.hovered,
                &mut looks.active,
                &mut looks.open,
            ] {
                (look.weak_bg_fill, look.bg_fill) = (face, face);
                look.fg_stroke.color = ON_COLOR;
            }
            ui.visuals_mut().override_text_color = None;
        }
        let shown = match face {
            Some(_) => RichText::new(name).color(ON_COLOR),
            None => RichText::new(name),
        };
        let own = &self.own;
        egui::ComboBox::from_id_salt("to")
            .width(width - 12.)
            .selected_text(shown)
            .truncate()
            .show_ui(ui, |ui| {
                ui.visuals_mut().override_text_color = Some(C::from_gray(208));
                ui.selectable_value(to, Destination::None, "(none)");
                ui.selectable_value(to, Destination::New, "New Track");
                ui.separator();
                for (m, there) in own.iter().enumerate().filter(|(_, r)| row.fits(r)) {
                    ui.selectable_value(to, Destination::Track(m), &there.name);
                }
            });
    }
    /// All markers are on one ruler, here and there.
    fn rulers(&mut self, ui: &mut egui::Ui) {
        let half = (ui.available_width() - GUTTER) / 2.;
        head(ui, half);
        let all = self.source.session.locations.iter();
        let count = all.filter(|l| l.end.is_none()).count();
        ui.horizontal(|ui| {
            ui.add_sized([half, 17.], egui::Label::new(format!("Markers ({count})")));
            let name = |on| if on { "Markers" } else { "(none)" };
            egui::ComboBox::from_id_salt("ruler")
                .width(half - 12.)
                .selected_text(name(self.what.markers))
                .show_ui(ui, |ui| {
                    for on in [false, true] {
                        ui.selectable_value(&mut self.what.markers, on, name(on));
                    }
                });
        });
    }
    /// The Track Data to Import dialog. Returns whether it is done.
    fn choose_data(&mut self, ui: &mut egui::Ui) -> bool {
        ui.set_width(490.);
        ui.heading("Track Data to Import");
        ui.horizontal(|ui| {
            if ui.button("All").clicked() {
                self.what.data = TrackData::ALL.into();
            }
            if ui.button("None").clicked() {
                self.what.data.clear();
            }
        });
        egui::Grid::new("track data").num_columns(2).show(ui, |ui| {
            for pair in DATA.chunks(2) {
                for (data, name) in pair {
                    let Some(data) = data else {
                        unchecked(ui, name);
                        continue;
                    };
                    let mut on = self.what.data.contains(data);
                    let part = matches!(data, TrackData::PluginSettings | TrackData::SideChain);
                    let able = !part || self.what.data.contains(&TrackData::Plugins);
                    if !able {
                        // They have nowhere to go without the plug-ins.
                        on = false;
                        self.what.data.remove(data);
                    }
                    let check = ui.add_enabled(able, egui::Checkbox::new(&mut on, *name));
                    let why = "These come along only with Plugin Assignments";
                    if check.on_disabled_hover_text(why).changed() {
                        match on {
                            true => self.what.data.insert(*data),
                            false => self.what.data.remove(data),
                        };
                    }
                }
                ui.end_row();
            }
        });
        let mut ok = struck(ui.ctx(), Key::Enter);
        let mut done = struck(ui.ctx(), Key::Escape);
        dialogs::buttons(ui, "OK", &mut ok, &mut done);
        if done && let Some(before) = self.choosing.take() {
            self.what.data = before;
        }
        ok || done
    }
}
/// In session import dialog order. Those without data are not there yet.
const DATA: [(Option<TrackData>, &str); 28] = [
    (Some(TrackData::Alternates), "Alternate Playlists"),
    (Some(TrackData::Media), "Clips and Media"),
    (Some(TrackData::ClipGain), "Clip Gain"),
    (Some(TrackData::ClipEffects), "Clip Effects"),
    (
        Some(TrackData::Volume),
        "Main Volume Automation and Setting",
    ),
    (Some(TrackData::Pan), "Main Pan Automation and Setting"),
    (Some(TrackData::Mute), "Main Mute Automation and Setting"),
    (Some(TrackData::Output), "Main Output Assignments"),
    (
        Some(TrackData::SendVolume),
        "Send Volume Automation and Setting",
    ),
    (Some(TrackData::SendPan), "Send Pan Automation and Setting"),
    (
        Some(TrackData::SendMute),
        "Send Mute Automation and Setting",
    ),
    (Some(TrackData::SendOutput), "Send Output Assignments"),
    (Some(TrackData::Plugins), "Plugin Assignments"),
    (
        Some(TrackData::PluginSettings),
        "Plugin Settings and Automation",
    ),
    (None, "Elastic Audio Track State"),
    (None, "ARA Track State"),
    (None, "HW Insert Assignments"),
    (None, "Voice Assignments"),
    (Some(TrackData::Input), "Input Assignments"),
    (Some(TrackData::SideChain), "Side-Chain Assignments"),
    (Some(TrackData::Active), "Track Active State"),
    (Some(TrackData::Comments), "Track Comments"),
    (Some(TrackData::Color), "Track Colors"),
    (None, "Track Markers"),
    (None, "Record Safe/Solo Safe Settings"),
    (None, "Track View Settings"),
    (Some(TrackData::Groups), "Mix/Edit Groups"),
    (None, "HEAT Switch Settings"),
];
fn unchecked(ui: &mut egui::Ui, name: &str) {
    ui.add_enabled(false, egui::Checkbox::new(&mut false, name));
}
fn combo(ui: &egui::Ui, id: &str, shown: &str) -> egui::ComboBox {
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width() - 12.)
        .selected_text(shown)
        .truncate()
}
fn cluster(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(LEFT - 14.);
        ui.strong(title);
        add(ui);
    });
}
fn head(ui: &mut egui::Ui, half: f32) {
    ui.horizontal(|ui| {
        for name in ["Source", "Destination"] {
            ui.add_sized([half, 17.], egui::Label::new(RichText::new(name).strong()));
        }
    });
}

impl Studio {
    pub(super) fn ask_session_data(&mut self) {
        if self.doc.is_none() {
            return;
        }
        if self.tape.live.is_some() {
            self.status = format!("Error · {}", live::BUSY);
            return;
        }
        let dialog = FileDialog::new()
            .set_title("Choose a file to import session data from")
            .add_filter("Sessions", &SOURCES);
        if let Some(path) = dialog.pick_file()
            && let Err(e) = self.read_session_data(path)
        {
            self.status = format!("Error · {e}");
        }
    }
    pub(super) fn recall_tracks(&mut self, path: PathBuf) -> Result<()> {
        self.read_session_data(path)?;
        if let Some(window) = &mut self.session_data {
            window.what.to.fill(Destination::New);
            window.what.map = TimeMap::Relative;
            window.audio = AudioMedia::Copy;
        }
        Ok(())
    }
    pub(super) fn import_revision(&mut self, revision: &brotools_engine::Revision) -> Result<()> {
        let (path, expected) = revision.verified_source()?;
        let source = Source::read(path)?;
        if source.digest != expected || !source.is_current() {
            return Err("Saved revision changed".into());
        }
        self.preview_session_data(source)
    }
    fn read_session_data(&mut self, path: PathBuf) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        self.preview_session_data(Source::read(path)?)
    }
    fn preview_session_data(&mut self, source: Source) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let after = self.selection.map(|s| s.0).or(self.paste_target);
        let quality = self.preferences.usual.quality;
        self.session_data = Some(Box::new(Window {
            quality,
            ..Window::new(source, doc, after)
        }));
        Ok(())
    }
    /// Recordings are being found and copied.
    pub(super) fn fetching(&self) -> bool {
        let data = self.session_data.as_ref();
        data.is_some_and(|w| w.job.is_some()) || self.workspace.copies() || self.rates.works()
    }
    /// The dialog goes, and what it copied with it. Returns whether nothing is left.
    pub(super) fn drop_session_data(&mut self) -> bool {
        let ready = self.session_data.take().and_then(|mut w| w.ready.take());
        let left = ready.map_or(String::new(), |ready| drop_copies(&ready.made));
        if left.is_empty() {
            return true;
        }
        self.status = format!("Error · {left}");
        false
    }
    /// See whether it can be done at all, and then look for the recordings.
    fn fetch_session_data(&mut self, w: &mut Window) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        if let TimeMap::Start(_) = w.what.map {
            let frame = doc.timecode.rate.read(&w.start);
            w.what.map = TimeMap::Start(frame.ok_or("there is no such timecode")?);
        }
        current(&w.source)?;
        w.what.missing.clear();
        let from_rate = w.source.session.sample_rate;
        let converts = from_rate != doc.sample_rate;
        let (source, gone) = match converts {
            true => w.source.session.at_rate(doc.sample_rate, &w.what)?,
            false => (w.source.session.clone(), vec![]),
        };
        w.gone = gone;
        doc.clone().import_session(&source, &w.what)?;
        let wanted = source.session_media(&w.what);
        let target = (w.audio == AudioMedia::Force && !wanted.is_empty())
            .then_some((doc.container, doc.bit_depth));
        if let Some((container, depth)) = target {
            let format = match container {
                brotools_engine::Container::Wav => "WAV",
                brotools_engine::Container::Aiff => "AIFF",
            };
            let depth = match depth {
                brotools_engine::Depth::Int16 => "16-bit",
                brotools_engine::Depth::Int24 => "24-bit",
                brotools_engine::Depth::Float => "32-bit float",
            };
            w.gone.push(format!(
                "Convert to {format}, {depth}, {} Hz. Files matching the container, bit depth and sample rate are copied unchanged. Conversion can round samples and leave unsupported metadata in the originals. Changing between WAV and AIFF keeps the time reference but leaves markers, loops and other file metadata behind.",doc.sample_rate
            ));
        }
        let folder = if w.audio != AudioMedia::Link && !wanted.is_empty() {
            let home = self.path.parent().unwrap_or(Path::new("."));
            let dialog = FileDialog::new().set_directory(home);
            let title = "Choose a location for the audio files";
            let Some(folder) = dialog.set_title(title).pick_folder() else {
                return Ok(());
            };
            Some(folder)
        } else if converts && !wanted.is_empty() {
            let folder = self.audio_files()?;
            std::fs::create_dir_all(&folder)?;
            Some(folder)
        } else {
            None
        };
        let convert = (converts || target.is_some()).then_some((Some(from_rate), w.quality));
        let consolidate = (w.audio == AudioMedia::Consolidate && !wanted.is_empty()).then(|| {
            w.gone.push("Consolidation creates trimmed WAV copies where possible. File metadata other than time reference may stay behind. Extra audio needed by edits is kept.".into());
            (w.what.clone(), (u64::from(w.handles_ms)*u64::from(doc.sample_rate)).div_ceil(1000))
        });
        let reserved = self.history.reserved(&self.path, doc);
        let from = w.source.project.clone();
        let (to, watch) = (self.path.clone(), Arc::new(Watch::default()));
        let seen = watch.clone();
        let job = move || {
            let rest = (&reserved, &*seen);
            source
                .fetch_in_format(
                    (&from, &to),
                    &wanted,
                    folder.as_deref(),
                    rest,
                    convert,
                    target,
                )
                .and_then(|made| match (consolidate, folder.as_deref()) {
                    (Some((what, handles)), Some(folder)) => {
                        made.consolidate_import(&to, folder, &what, handles, &reserved, &seen)
                    }
                    _ => Ok(made),
                })
                .map_err(|e| e.to_string())
        };
        let worker = thread::Builder::new().name("session-data".into());
        w.job = Some((worker.spawn(job)?, watch));
        Ok(())
    }
    /// The recordings are there. Say what will be different, or go ahead.
    fn weigh_session_data(&mut self, w: &mut Window, made: Fetched) -> Result<bool> {
        w.what.missing = made.missing.keys().cloned().collect();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let tried = doc.clone().import_session(&made.session, &w.what);
        let done = tried.map_err(|e| discard(&made.files, e))?;
        let mut notes = done.notes;
        let gone = made.missing.iter();
        notes.extend(gone.map(|(path, why)| format!("{}: {why}", path.display())));
        notes.extend(w.source.left_out.iter().chain(&w.gone).cloned());
        let ready = Ready {
            made,
            notes,
            shown: false,
        };
        if !ready.notes.is_empty() {
            w.ready = Some(ready);
            return Ok(false);
        }
        self.import_session_data(w, &ready)?;
        Ok(true)
    }
    /// All of it is one step. Copies go again if nothing comes of it.
    fn import_session_data(&mut self, w: &Window, ready: &Ready) -> Result<()> {
        let done = self.take_session_data(w, ready);
        done.map_err(|e| discard(&ready.made.files, e))
    }
    fn take_session_data(&mut self, w: &Window, ready: &Ready) -> Result<()> {
        if self.tape.live.is_some() {
            return Err(live::BUSY.into());
        }
        current(&w.source)?;
        self.catch_up();
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        if track_names(&before) != w.tracks {
            return Err("the tracks of this session have changed. Choose the source again".into());
        }
        let mut next = before.clone();
        let done = next.import_session(&ready.made.session, &w.what)?;
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        if let Some(&first) = done.tracks.first() {
            self.pick(first);
            self.reveal = Some(first);
        }
        self.status = format!("Imported session data from {}", w.source.name());
        Ok(())
    }

    pub(super) fn session_data_window(&mut self, ctx: &egui::Context) {
        let Some(mut w) = self.session_data.take() else {
            return;
        };
        let mut close = false;
        if let Some((_, watch)) = &w.job {
            ctx.request_repaint_after(Duration::from_millis(50));
            egui::Modal::new("session data job".into()).show(ctx, |ui| {
                ui.set_width(360.);
                ui.heading("Import Session Data");
                ui.label("Reading the audio files of the source session");
                ui.add(egui::ProgressBar::new(watch.share()));
                if ui.button("Cancel").clicked() || struck(ctx, Key::Escape) {
                    watch.cancel();
                }
            });
            // Whatever was pressed in this frame counts before the end of the work.
            match self.finish_fetching(&mut w) {
                Ok(done) => close = done,
                Err(e) => w.error = e.to_string(),
            }
        } else if w.ready.is_some() {
            close = self.confirm_session_data(ctx, &mut w);
        } else if w.choosing.is_some() {
            let modal = egui::Modal::new("track data".into());
            if modal.show(ctx, |ui| w.choose_data(ui)).inner {
                w.choosing = None;
            }
        } else {
            close = self.session_data_form(ctx, &mut w);
        }
        if !close {
            self.session_data = Some(w);
        }
    }
    /// Take what the worker found, unless it was given up meanwhile. Returns
    /// whether the import is done.
    fn finish_fetching(&mut self, w: &mut Window) -> Result<bool> {
        let Some((job, watch)) = w.job.take_if(|(job, _)| job.is_finished()) else {
            return Ok(false);
        };
        let made = job.join().map_err(|_| "the worker failed")??;
        if let Err(e) = watch.go_on() {
            return Err(discard(&made.files, e));
        }
        self.weigh_session_data(w, made)
    }
    /// What will not be as it is in the source. Returns whether it is over.
    fn confirm_session_data(&mut self, ctx: &egui::Context, w: &mut Window) -> bool {
        let Some(mut ready) = w.ready.take() else {
            return false;
        };
        let read = std::mem::replace(&mut ready.shown, true);
        let mut ok = read && struck(ctx, Key::Enter);
        let mut back = struck(ctx, Key::Escape);
        egui::Modal::new("session data notes".into()).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 100.).clamp(420., 720.));
            ui.heading("Not everything comes across");
            ui.label("Nothing has changed yet. These session data will differ from the source:");
            let list = egui::ScrollArea::vertical().auto_shrink([false, true]);
            let list = list.max_height(ctx.content_rect().height() * 0.45);
            list.show(ui, |ui| {
                for line in &ready.notes {
                    ui.label(line);
                }
            });
            dialogs::buttons(ui, "Import", &mut ok, &mut back);
        });
        if back {
            // The copies are of no use without the import.
            w.error = drop_copies(&ready.made);
        } else if ok {
            match self.import_session_data(w, &ready) {
                Ok(()) => return true,
                Err(e) => w.error = e.to_string(),
            }
        } else {
            w.ready = Some(ready);
        }
        false
    }
    fn session_data_form(&mut self, ctx: &egui::Context, w: &mut Window) -> bool {
        let Some(doc) = &self.doc else { return true };
        w.keys(ctx);
        // An open menu closes first.
        let menu = egui::Popup::is_any_open(ctx);
        // A field that is typed in takes these keys for itself.
        let free = !menu && !ctx.wants_keyboard_input();
        let pressed = |key| free && struck(ctx, key);
        let (mut ok, mut cancel) = (pressed(Key::Enter), pressed(Key::Escape));
        let room = ctx.content_rect().size() - vec2(60., 60.);
        let size = SIZE.min(room.max(vec2(700., 300.)));
        egui::Modal::new("session data".into()).show(ctx, |ui| {
            ui.set_width(size.x);
            ui.heading("Import Session Data");
            let high = size.y - 90.;
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(LEFT + GUTTER);
                    let scroll = egui::ScrollArea::vertical().id_salt("options");
                    let scroll = scroll.max_height(high).auto_shrink([false; 2]);
                    scroll.show(ui, |ui| w.options(ui, doc));
                });
                ui.vertical(|ui| {
                    ui.set_height(high);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut w.markers_tab, true, "Marker Rulers");
                        ui.selectable_value(&mut w.markers_tab, false, "Tracks");
                    });
                    match w.markers_tab {
                        true => w.rulers(ui),
                        false => w.list(ui),
                    }
                });
            });
            if !w.error.is_empty() {
                ui.colored_label(skin::RED, &w.error);
            }
            dialogs::buttons(ui, "OK", &mut ok, &mut cancel);
        });
        if cancel {
            return true;
        }
        if ok {
            w.error.clear();
            if let Err(e) = self.fetch_session_data(w) {
                w.error = e.to_string();
            }
        }
        false
    }
}
fn current(source: &Source) -> Result<()> {
    match source.is_current() {
        true => Ok(()),
        false => Err("The source session has changed since it was read. Choose it again".into()),
    }
}

#[cfg(test)]
#[path = "import_data_tests.rs"]
mod tests;
