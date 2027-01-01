//! The Surround window: the meters of an output or a bus that is wider than stereo, the
//! panner of the tracks and sends that play into it, and the ADM file of an output.
use super::*;
use brotools_engine::{
    Committed, Depth, Format, Layout, MixSource, Mixdown, Position, Surround, SurroundPoint,
    WideStrips,
};
use skin::*;
use std::collections::BTreeMap;

const SIZE: egui::Vec2 = vec2(620., 360.);
/// Channels as the panel of a mixer has them, whatever the order of the device is.
const PANEL: [&str; 14] = [
    "L", "C", "R", "Ls", "Rs", "Lss", "Rss", "Lsr", "Rsr", "LFE", "Ltf", "Rtf", "Ltr", "Rtr",
];

/// A track by its mark, whatever its place is by now, or one of its sends by the same.
type Source = (u64, Option<u64>);

#[derive(Default)]
pub(super) struct Window {
    pub open: bool,
    chosen: Option<WideStrips>,
    source: Option<Source>,
    /// What is being changed on it, until the mouse lets go.
    draft: Option<(Source, Surround)>,
    /// The strips of each output and bus while it plays, a pair of channels in each.
    pub strips: BTreeMap<WideStrips, Vec<usize>>,
    levels: BTreeMap<WideStrips, Vec<f32>>,
    /// How many channels the last player was made for, if that matters.
    pub made: Option<usize>,
}
impl Window {
    /// Another session has other tracks, also where they have the same marks.
    pub fn forget(&mut self) {
        (self.source, self.draft) = (None, None);
    }
    pub fn listen(&mut self, mixer: Option<&brotools_engine::Mixer>) {
        for (output, strips) in &self.strips {
            let levels = self.levels.entry(*output).or_default();
            levels.resize(strips.len() * 2, 0.);
            let fresh = strips
                .iter()
                .flat_map(|i| mixer.map(|m| m.take_channels(*i)).unwrap_or_default());
            for (bar, peak) in levels.iter_mut().zip(fresh) {
                *bar = (*bar * 0.9).max(peak);
                if *bar < 1e-4 {
                    *bar = 0.;
                }
            }
        }
    }
}
impl Studio {
    pub(super) fn open_surround(&mut self) {
        self.surround.open = true;
    }
    /// Returns a key meant for the session.
    pub(super) fn surround_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.surround.open || self.doc.is_none() {
            self.surround.open = false;
            self.surround.forget();
            return None;
        }
        let shell = window::Shell {
            id: egui::Id::new("Surround"),
            title: "Surround",
            size: SIZE,
            least: SIZE,
        };
        let mut own = std::mem::take(&mut self.surround);
        let (mut done, mut export) = (None, None);
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| {
                egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
                    if let Some(doc) = &self.doc {
                        (done, export) = own.face(ui, doc, self.cursor, self.ears.channels());
                    }
                });
            });
        });
        own.open = open;
        self.surround = own;
        let mut told = Ok(());
        if let Some(((id, send), new)) = done {
            told = self.arrange("Surround panner", |doc| {
                let own = |t: &brotools_engine::Track| t.props.mark.id() == Some(id);
                let t = doc
                    .tracks
                    .iter()
                    .position(own)
                    .ok_or("this track is gone")?;
                // The other side has a send of its own to the same bus, in the same order.
                let way = send.map(|id| {
                    let sends = &doc.tracks[t].routing.sends;
                    let n = sends.iter().position(|s| s.mark.id() == Some(id));
                    let n = n.ok_or("this send is gone")?;
                    let bus = sends[n].bus.clone();
                    let before = sends[..n].iter().filter(|s| s.bus == bus).count();
                    Ok::<_, &str>((bus, before))
                });
                let way = way.transpose()?;
                for side in doc.sides(t) {
                    let track = &mut doc.tracks[side];
                    let to = match &way {
                        None => Some(&mut track.props.surround),
                        Some((bus, before)) => {
                            let mut sends = track.routing.sends.iter_mut();
                            let same = sends.by_ref().filter(|s| s.bus == *bus);
                            same.map(|s| &mut s.surround).nth(*before)
                        }
                    };
                    if let Some(to) = to {
                        *to = Some(Box::new(new.clone()));
                    }
                }
                Ok(())
            });
        } else if let Some(output) = export {
            told = self.export_adm(output);
        }
        if let Err(e) = told {
            self.status = format!("Error · {e}");
        }
        key
    }
    fn export_adm(&mut self, output: usize) -> Result<()> {
        let folder = self.path.parent().unwrap_or(std::path::Path::new(""));
        let folder = folder.join("Bounced Files");
        let stem = self.path.file_stem().unwrap_or_default();
        let stem = stem.to_string_lossy().into_owned();
        let mut names = (1..).map(|n| match n {
            1 => format!("{stem} ADM"),
            n => format!("{stem} ADM {n}"),
        });
        let free = |n: &String| !folder.join(format!("{n}.wav")).exists();
        let options = Mixdown {
            sources: vec![MixSource::Output(output)],
            range: self.time_range().filter(|r| !r.is_empty()),
            name: names.find(free).ok_or("no name left")?,
            folder,
            format: Format::Interleaved,
            depth: Depth::Int24,
            stems: false,
        };
        self.render("ADM BWF", move |doc, path, pool, reserved, watch| {
            Ok(Committed {
                files: doc.export_adm(path, pool, &options, reserved, watch)?,
                ..Default::default()
            })
        })
    }
}
impl Window {
    /// Returns what has another place, and the output whose ADM file is asked for.
    fn face(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Session,
        cursor: u64,
        device: Option<usize>,
    ) -> (Option<(Source, Surround)>, Option<usize>) {
        let outputs = doc.outputs.iter().enumerate();
        let outputs = outputs.filter_map(|(i, o)| Some((WideStrips::Output(i), &o.name, o.wide?)));
        let buses = doc.tracks.iter().enumerate();
        let buses = buses.filter_map(|(i, t)| Some((WideStrips::Bus(i), &t.name, t.routing.wide?)));
        let all = outputs.chain(buses).collect::<Vec<_>>();
        let chosen = all.iter().find(|o| Some(o.0) == self.chosen);
        let Some(&(place, name, layout)) = chosen.or(all.first()) else {
            self.forget();
            ui.label("No output and no bus is wider than stereo yet. Choose 5.1, 7.1 or 7.1.4 as the format of a path on the Output page or of an auxiliary on the Bus page of Setup > I/O.");
            return (None, None);
        };
        self.chosen = Some(place);
        let (mut done, mut export) = (None, None);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(270.);
                egui::ComboBox::from_id_salt("surround output")
                    .selected_text(format!("{name} · {}", layout.name()))
                    .show_ui(ui, |ui| {
                        for (place, name, layout) in &all {
                            let name = format!("{name} · {}", layout.name());
                            ui.selectable_value(&mut self.chosen, Some(*place), name);
                        }
                    });
                self.meters(ui, place, layout);
                let wide = layout.speakers().len();
                let own = match place {
                    WideStrips::Output(i) => &doc.outputs[i],
                    WideStrips::Bus(i) => {
                        let to = doc.tracks[i].routing.output.as_deref();
                        ui.label(format!("Plays into {}", to.unwrap_or("Master")));
                        return;
                    }
                };
                let first = usize::from(own.first);
                ui.label(match device {
                    Some(n) if first + wide <= n => {
                        format!("Plays on outputs {} to {}", first + 1, first + wide)
                    }
                    Some(_) => format!("Folded down to outputs {} and {}", first + 1, first + 2),
                    None => "How it plays shows once the interface is in use.".into(),
                });
                let adm = ui
                    .button("Export ADM BWF…")
                    .on_hover_text("The bed, and every object with its positions, beside the session in Bounced Files");
                if let WideStrips::Output(i) = place {
                    export = adm.clicked().then_some(i);
                }
            });
            ui.separator();
            ui.vertical(|ui| done = self.panner(ui, doc, name, cursor));
        });
        (done, export)
    }
    fn meters(&self, ui: &mut egui::Ui, place: WideStrips, layout: Layout) {
        let (all, _) = ui.allocate_exact_size(vec2(260., 180.), egui::Sense::hover());
        let speakers = layout.speakers();
        let column = |name: &&str| speakers.iter().position(|s| s.name == *name);
        let order = PANEL.iter().filter_map(column).collect::<Vec<_>>();
        let levels = self.levels.get(&place);
        for (column, n) in order.into_iter().enumerate() {
            let left = all.left() + column as f32 * 21.;
            let bar = Rect::from_min_size(pos2(left, all.top()), vec2(15., 160.));
            ui.painter().rect_filled(bar, 0., WELL);
            let level = levels.and_then(|l| l.get(n)).copied().unwrap_or_default();
            let full = (1. + 20. * level.max(1e-6).log10() / 60.).clamp(0., 1.);
            let top = bar.bottom() - bar.height() * full;
            let ink = if level >= 1. { RED } else { NUMBER };
            let bar = Rect::from_min_max(pos2(bar.left(), top), bar.max);
            ui.painter().rect_filled(bar, 0., ink);
            let foot = pos2(left + 7.5, all.bottom() - 8.);
            let name = speakers[n].name;
            text(ui, foot, Align2::CENTER_CENTER, 9., LABEL, name);
        }
    }
    fn panner(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Session,
        name: &str,
        cursor: u64,
    ) -> Option<(Source, Surround)> {
        // One side of a pair stands for both.
        let tracks = (0..doc.tracks.len())
            .filter(|t| doc.tracks[*t].has_place() && doc.is_active(*t))
            .filter(|t| doc.sides(*t).first() == Some(t));
        let ways = tracks.flat_map(|t| {
            let (own, id) = (&doc.tracks[t], doc.tracks[t].props.mark.id());
            let plays = own.routing.output.as_deref() == Some(name);
            let sends = own.routing.sends.iter().enumerate();
            let sends = sends.filter(|(_, s)| s.bus == name);
            let sends = sends.filter_map(move |(n, s)| {
                let title = format!("{} · Send {}", own.name, n + 1);
                Some(((id?, Some(s.mark.id()?)), title, s.surround.as_deref()))
            });
            let place = own.props.surround.as_deref();
            let track = id.filter(|_| plays);
            let track = track.map(|id| ((id, None), own.name.clone(), place));
            track.into_iter().chain(sends)
        });
        let ways = ways.collect::<Vec<_>>();
        let known = ways.iter().find(|w| Some(w.0) == self.source);
        let Some((own_id, title, now)) = known.or(ways.first()) else {
            self.forget();
            ui.label("No track plays or sends into it.");
            return None;
        };
        let own_id = *own_id;
        self.source = Some(own_id);
        egui::ComboBox::from_id_salt("surround track")
            .width(200.)
            .selected_text(title)
            .show_ui(ui, |ui| {
                for (id, title, _) in &ways {
                    ui.selectable_value(&mut self.source, Some(*id), title);
                }
            });
        // Without its track, or a place there, what was begun is over.
        let draft = self.draft.take().filter(|d| d.0 == own_id);
        let Some(now) = *now else {
            ui.label("This plays on the front pair.");
            let place = ui.button("Place It");
            return place.clicked().then(|| (own_id, Surround::default()));
        };
        let mut own = draft.map_or_else(|| now.clone(), |d| d.1);
        let mut at = own.at(cursor);
        let (pad, touch) = ui.allocate_exact_size(vec2(130., 130.), egui::Sense::click_and_drag());
        ui.painter().rect_filled(pad, 2., WELL);
        let thin = Stroke::new(1_f32, LABEL.gamma_multiply(0.4));
        ui.painter().vline(pad.center().x, pad.y_range(), thin);
        ui.painter().hline(pad.x_range(), pad.center().y, thin);
        let mut moved = false;
        if let Some(mouse) = touch.interact_pointer_pos()
            && (touch.dragged() || touch.clicked())
        {
            at.x = ((mouse.x - pad.center().x) / pad.width() * 2.).clamp(-1., 1.);
            at.y = ((pad.center().y - mouse.y) / pad.height() * 2.).clamp(-1., 1.);
            moved = true;
        }
        let spot = pos2(
            pad.center().x + at.x * pad.width() / 2.,
            pad.center().y - at.y * pad.height() / 2.,
        );
        ui.painter().circle_filled(spot, 5., ACCENT);
        let mut settled = touch.drag_stopped() || touch.clicked();
        egui::Grid::new("surround panner").show(ui, |ui| {
            let mut row = |ui: &mut egui::Ui, name: &str, value: &mut f32, from: f32| {
                let label = ui.label(name);
                let mut shown = *value * 100.;
                let slider = egui::Slider::new(&mut shown, from..=100.).suffix(" %");
                let slider = ui.add(slider.fixed_decimals(0)).labelled_by(label.id);
                ui.end_row();
                let changed = slider.changed();
                if changed {
                    *value = shown / 100.;
                }
                settled |= slider.drag_stopped() || changed && !slider.dragged();
                changed
            };
            moved |= row(ui, "Left/Right", &mut at.x, -100.);
            moved |= row(ui, "Front/Rear", &mut at.y, -100.);
            moved |= row(ui, "Height", &mut at.z, 0.);
            row(ui, "Width", &mut own.width, 0.);
            row(ui, "Center %", &mut own.center, 0.);
            row(ui, "LFE", &mut own.lfe, 0.);
        });
        if moved {
            put(&mut own, cursor, at);
        }
        ui.horizontal(|ui| {
            // Only what plays into an output can be one in its file.
            if own_id.1.is_none() && matches!(self.chosen, Some(WideStrips::Output(_))) {
                settled |= ui.checkbox(&mut own.object, "Object").changed();
            }
            let point = ui.button("Set Point").on_hover_text(
                "Keeps this place at the cursor. From the first point on, moves count at the cursor",
            );
            if point.clicked() {
                write(&mut own, cursor, at);
                settled = true;
            }
            let any = !own.points.is_empty();
            let clear = ui.add_enabled(any, egui::Button::new("Clear Points"));
            if clear.clicked() {
                (own.at, own.points) = (at, Default::default());
                settled = true;
            }
        });
        if own == *now {
            return None;
        }
        if settled {
            return Some((own_id, own));
        }
        self.draft = Some((own_id, own));
        None
    }
}
/// Puts it there. Once it moves over time, that counts at the cursor.
fn put(own: &mut Surround, cursor: u64, at: Position) {
    match own.points.is_empty() {
        true => own.at = at,
        false => write(own, cursor, at),
    }
}
fn write(own: &mut Surround, frame: u64, at: Position) {
    let mut all = own.points.to_vec();
    let n = all.partition_point(|p| p.frame < frame);
    match all.get_mut(n).filter(|p| p.frame == frame) {
        Some(p) => p.at = at,
        None => all.insert(n, SurroundPoint { frame, at }),
    }
    own.points = all.into();
}
