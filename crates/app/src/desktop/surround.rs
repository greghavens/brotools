//! The Surround window: the meters of an output or a bus that is wider than stereo, the
//! panner of the tracks and sends that play into it, and the ADM file of an output.
use super::*;
mod spin;
use brotools_engine::{
    Axis, Committed, Depth, Format, Layout, MixSource, Mixdown, Position, Surround, WideStrips,
};
use skin::*;
use std::collections::BTreeMap;

const SIZE: egui::Vec2 = vec2(620., 486.);
/// Channels as the panel of a mixer has them, whatever the order of the device is.
const PANEL: [&str; 14] = [
    "L", "C", "R", "Ls", "Rs", "Lss", "Rss", "Lsr", "Rsr", "LFE", "Ltf", "Rtf", "Ltr", "Rtr",
];

/// A track by its mark, whatever its place is by now, or one of its sends by the same.
type Source = (u64, Option<u64>);
const OFFSETS: [[Axis; 3]; 2] = [
    [Axis::LeftX, Axis::LeftY, Axis::LeftZ],
    [Axis::RightX, Axis::RightY, Axis::RightZ],
];
struct Delivery {
    output: usize,
    /// None keeps separate objects in ADM.
    target: Option<Layout>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum View {
    #[default]
    Top,
    Rear,
}
impl View {
    /// Coordinates on the pad, measured from the lower left.
    fn point(self, at: Position) -> egui::Vec2 {
        let y = match self {
            Self::Top => (at.y + 1.) * 0.5,
            Self::Rear => at.z,
        };
        vec2((at.x + 1.) * 0.5, y)
    }
}
// Always measure from the press. A trip beyond a room edge and back
// should leave the original scale or radius intact.
#[derive(Clone, Copy)]
enum Motion {
    Orbit(f32, f32, f32),
    Spread([f32; 3]),
}
impl Motion {
    fn start(own: &Surround, scale: bool) -> Self {
        if scale {
            Self::Spread([own.width, own.depth_scale, own.height_scale])
        } else {
            Self::Orbit(own.at.x, own.at.y, own.yaw)
        }
    }
    fn apply(self, delta: f32, to: &mut Surround) -> [Axis; 3] {
        match self {
            Self::Orbit(x, y, yaw) => {
                // Keep each stored yaw segment continuous across its two endpoints.
                to.yaw = (yaw + delta).clamp(-180., 180.);
                let (sin, cos) = (to.yaw - yaw).to_radians().sin_cos();
                to.at.x = (x * cos + y * sin).clamp(-1., 1.);
                to.at.y = (y * cos - x * sin).clamp(-1., 1.);
                [Axis::Front, Axis::Depth, Axis::Yaw]
            }
            Self::Spread(scales) => {
                [to.width, to.depth_scale, to.height_scale] =
                    scales.map(|s| (s + delta / 100.).clamp(0., 1.));
                [Axis::Width, Axis::DepthScale, Axis::HeightScale]
            }
        }
    }
}
#[test]
fn stereo_macros_use_initial_values_and_only_their_three_axes() {
    let mut pan = Surround {
        at: Position {
            x: 0.,
            y: 0.75,
            z: 0.4,
        },
        yaw: 60.,
        width: 0.75,
        depth_scale: 0.25,
        height_scale: 0.5,
        spread: 0.7,
        ..Surround::default()
    };
    let original = pan.clone();
    let orbit = Motion::start(&pan, false);
    assert_eq!(
        orbit.apply(90., &mut pan),
        [Axis::Front, Axis::Depth, Axis::Yaw]
    );
    assert!((pan.at.x - 0.75).abs() < 1e-6 && pan.at.y.abs() < 1e-6);
    assert_eq!(pan.yaw, 150.);
    orbit.apply(400., &mut pan);
    assert_eq!(pan.yaw, 180.);
    assert!((pan.at.y + 0.375).abs() < 1e-6);
    orbit.apply(0., &mut pan);
    let spread = Motion::start(&pan, true);
    assert_eq!(
        spread.apply(50., &mut pan),
        [Axis::Width, Axis::DepthScale, Axis::HeightScale]
    );
    assert_eq!(
        [pan.width, pan.depth_scale, pan.height_scale],
        [1., 0.75, 1.]
    );
    spread.apply(-20., &mut pan);
    assert!((pan.width - 0.55).abs() < 1e-6);
    spread.apply(0., &mut pan);
    assert_eq!(pan, original);
}
struct Grip {
    origin: egui::Vec2,
    start: egui::Vec2,
    horizontal: Option<bool>,
}
impl Grip {
    fn move_to(
        &mut self,
        view: View,
        mouse: egui::Vec2,
        keys: egui::Modifiers,
        at: &mut Position,
        rides: &mut Vec<Axis>,
    ) {
        let delta = mouse - self.start;
        if keys.shift && self.horizontal.is_none() && delta == egui::Vec2::ZERO {
            return;
        }
        let point = if keys.command {
            self.origin + delta * 0.1
        } else {
            mouse
        };
        let lock = keys.shift.then(|| {
            *self
                .horizontal
                .get_or_insert(delta.x.abs() >= delta.y.abs())
        });
        if lock != Some(false) {
            at.x = (point.x * 2. - 1.).clamp(-1., 1.);
            rides.push(Axis::Front);
        }
        if lock != Some(true) {
            match view {
                View::Top => {
                    at.y = (point.y * 2. - 1.).clamp(-1., 1.);
                    rides.push(Axis::Depth);
                }
                View::Rear => {
                    at.z = point.y.clamp(0., 1.);
                    rides.push(Axis::Height);
                }
            }
        }
    }
}
#[test]
fn fine_rear_motion_locks_height_and_leaves_depth_alone() {
    let mut at = Position {
        x: 0.,
        y: -0.75,
        z: 0.5,
    };
    let start = View::Rear.point(at);
    let mut grip = Grip {
        origin: start,
        start,
        horizontal: None,
    };
    let mut rides = Vec::new();
    let keys = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
    grip.move_to(View::Rear, start, keys, &mut at, &mut rides);
    assert!(rides.is_empty());
    assert_eq!(grip.horizontal, None);
    grip.move_to(View::Rear, vec2(0.51, 1.), keys, &mut at, &mut rides);
    assert_eq!(rides, [Axis::Height]);
    assert_eq!(
        at,
        Position {
            x: 0.,
            y: -0.75,
            z: 0.55
        }
    );
    rides.clear();
    grip.move_to(View::Rear, vec2(1., 0.25), keys, &mut at, &mut rides);
    assert_eq!(rides, [Axis::Height]);
    assert_eq!(at.x, 0.);
    let height = at.z;
    rides.clear();
    grip.move_to(
        View::Top,
        vec2(1., 0.),
        egui::Modifiers::NONE,
        &mut at,
        &mut rides,
    );
    assert_eq!(rides, [Axis::Front, Axis::Depth]);
    assert_eq!(
        at,
        Position {
            x: 1.,
            y: -1.,
            z: height
        }
    );
}
#[test]
fn linked_offsets_follow_one_axis_on_one_panner() {
    let mut window = Window::default();
    let id = (1, None);
    window.linked.insert(id);
    let original = Surround {
        offsets: [[-0.4, 0.1, -0.2], [0.7, -0.3, 0.25]],
        ..Default::default()
    };
    for channel in [0, 1] {
        window.channel = Some(channel);
        for (n, axis) in OFFSETS[channel].into_iter().enumerate() {
            let mut to = original.clone();
            let mut rides = vec![axis];
            window.pair_offsets(id, &original, &mut to, &mut rides);
            assert_eq!(to, original);
            assert_eq!(rides, [axis]);
            to.offsets[channel][n] = 0.625;
            let mut expected = to.clone();
            window.pair_offsets((1, Some(2)), &original, &mut to, &mut rides);
            assert_eq!(to, expected);
            window.pair_offsets(id, &original, &mut to, &mut rides);
            expected.offsets[1 - channel][n] = if n == 0 { -0.625 } else { 0.625 };
            assert_eq!(to, expected);
            assert_eq!(rides, [axis, OFFSETS[1 - channel][n]]);
        }
    }
    window.forget();
    assert!(window.linked.is_empty());
}

#[test]
fn linked_offsets_release_as_one_edit_and_respect_unwritable_partners() -> Result<()> {
    let mut w = tools::tests::Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    doc.mark_tracks();
    let track = &mut doc.tracks[0];
    track.pan = Some(brotools_engine::Pan {
        left: -1.,
        right: Some(1.),
        center: -3.,
    });
    track.props.surround = Some(Box::default());
    let source = (track.props.mark.id().unwrap(), None);
    w.studio.put_curves(doc)?;
    let before = w.studio.doc.clone();
    w.studio.surround.channel = Some(0);
    w.studio.surround.linked.insert(source);
    let mut current = Surround::default();
    for x in [-0.75, -0.5] {
        let mut to = current.clone();
        to.offsets[0][0] = x;
        let mut axes = vec![Axis::LeftX];
        w.studio
            .surround
            .pair_offsets(source, &current, &mut to, &mut axes);
        let rides = axes
            .into_iter()
            .map(|a| (a, to.spot(a)))
            .collect::<Vec<_>>();
        w.studio.ride_room(source, &rides)?;
        current = to;
    }
    w.studio.rest_mix();
    w.studio.surround.linked.remove(&source);
    let pan = w.studio.doc.as_ref().unwrap().tracks[0]
        .props
        .surround
        .as_deref()
        .unwrap();
    assert_eq!(pan, &current);
    w.studio.action(Action::Undo(false));
    assert_eq!(w.studio.doc, before);
    let mut next = w.studio.doc.clone().unwrap();
    next.tracks[0]
        .props
        .surround
        .as_mut()
        .unwrap()
        .keep(Axis::RightX, 0, 0.9);
    w.studio.put_curves(next)?;
    let locked = w.studio.doc.clone();
    w.studio.surround.linked.insert(source);
    w.studio
        .ride_room(source, &[(Axis::LeftX, 0.3), (Axis::RightX, 0.7)])?;
    w.studio.rest_mix();
    assert_eq!(w.studio.doc, locked);
    Ok(())
}

#[test]
fn open_the_requested_surround_track_and_send() -> Result<()> {
    use brotools_engine::{Send, Track};
    let mut w = tools::tests::Window::new()?;
    let mut doc = w.studio.doc.clone().unwrap();
    let mut aux = Track::auxiliary("Speaker path".into());
    aux.routing.wide = Some(Layout::Five);
    let t = &mut doc.tracks[1];
    t.routing.output = Some(aux.name.clone());
    t.routing.sends.push(Send {
        bus: aux.name.clone(),
        gain: 1.,
        ..Default::default()
    });
    let path = WideStrips::Bus(doc.tracks.len());
    let mut group = Track::auxiliary("Linked room".into());
    group.routing.wide = Some(Layout::Seven);
    group.routing.output = Some(aux.name.clone());
    group.props.surround = Some(Box::new(Surround::bed()));
    group.routing.sends.push(Send {
        bus: aux.name.clone(),
        gain: 0.,
        surround: Some(Box::new(Surround::bed())),
        ..Default::default()
    });
    doc.tracks.extend([aux, group]);
    w.studio.put_curves(doc)?;
    let doc = w.studio.doc.as_ref().unwrap();
    assert_eq!(paths::Names::of(doc).wide["Speaker path"], path);
    let t = &doc.tracks[1];
    let id = t.props.mark.id().unwrap();
    let send = t.routing.sends[0].mark.id().unwrap();
    for (slot, mark) in [(Some(0), Some(send)), (None, None)] {
        w.studio.answer(1, tracks::Ask::Panner(path, slot));
        w.frame(vec![]);
        assert!(w.studio.surround.open);
        assert_eq!(w.studio.surround.chosen, Some(path));
        assert_eq!(w.studio.surround.source, Some((id, mark)));
    }
    let doc = w.studio.doc.as_ref().unwrap();
    let index = doc.tracks.len() - 1;
    let bus = &doc.tracks[index];
    let id = bus.props.mark.id().unwrap();
    let send = bus.routing.sends[0].mark.id().unwrap();
    for (slot, mark) in [(None, None), (Some(0), Some(send))] {
        w.studio.answer(index, tracks::Ask::Panner(path, slot));
        w.frame(vec![]);
        assert_eq!(w.studio.surround.source, Some((id, mark)));
        assert!(w.studio.surround.channel.is_none());
    }
    Ok(())
}
#[derive(Default)]
pub(super) struct Window {
    view: View,
    channel: Option<usize>,
    linked: std::collections::BTreeSet<Source>,
    grip: Option<Grip>,
    motion: Option<(Source, Motion, f32)>,
    spin: spin::Spin,
    write_spin: Option<Source>,
    hold: Option<spin::Hold>,
    can_spin: bool,
    turns: Option<f64>,
    press: Option<(Source, bool)>,
    pub open: bool,
    chosen: Option<WideStrips>,
    source: Option<Source>,
    /// What is being changed on it, until the mouse lets go.
    draft: Option<(Source, Surround)>,
    /// The controls that a hand is on, and where it has them.
    rides: Vec<(Axis, f32)>,
    /// The strips of each output and bus while it plays, a pair of channels in each.
    pub strips: BTreeMap<WideStrips, Vec<usize>>,
    levels: BTreeMap<WideStrips, Vec<f32>>,
    /// How many channels the last player was made for, if that matters.
    pub made: Option<usize>,
}
impl Window {
    pub(super) fn focus(
        &mut self,
        doc: &Session,
        i: usize,
        path: WideStrips,
        slot: Option<usize>,
    ) -> Option<()> {
        let first = *doc.sides(i).first()?;
        let track = doc.tracks.get(first)?;
        if !track.can_anchor() || !doc.is_active(first) {
            return None;
        }
        let send = if let Some(n) = slot {
            let sends = &doc.tracks.get(i)?.routing.sends;
            let name = &sends.get(n)?.bus;
            let before = sends[..n].iter().filter(|s| &s.bus == name).count();
            Some(
                track
                    .routing
                    .sends
                    .iter()
                    .filter(|s| &s.bus == name)
                    .nth(before)?
                    .mark
                    .id()?,
            )
        } else {
            None
        };
        self.source = Some((track.props.mark.id()?, send));
        self.chosen = Some(path);
        self.draft = None;
        self.grip = None;
        self.open = true;
        Some(())
    }
    /// Another session has other tracks, also where they have the same marks.
    pub fn forget(&mut self) {
        (self.source, self.draft, self.motion) = (None, None, None);
        self.linked.clear();
    }
    /// Only a move changes the other channel. Turning the link on or off
    /// leaves both positions and their automation intact.
    fn pair_offsets(
        &self,
        source: Source,
        from: &Surround,
        to: &mut Surround,
        rides: &mut Vec<Axis>,
    ) {
        let Some(channel) = self.channel.filter(|_| self.linked.contains(&source)) else {
            return;
        };
        let other = 1 - channel;
        for (n, axis) in OFFSETS[channel].into_iter().enumerate() {
            if !rides.contains(&axis) {
                continue;
            }
            let value = to.offsets[channel][n];
            let follow = if n == 0 { -value } else { value };
            // A stationary drag can hold a matched pair in Touch mode.
            // It must not move an unmatched partner just from a press.
            if value != from.offsets[channel][n] || to.offsets[other][n] == follow {
                to.offsets[other][n] = follow;
                rides.push(OFFSETS[other][n]);
            }
        }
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
/// The track of this source and the other side of its pair, each with the place of the
/// send. The other side has one of its own to the same bus, in the same order.
fn sides(doc: &Session, (id, send): Source) -> Result<Vec<(usize, Option<usize>)>> {
    let own = |t: &brotools_engine::Track| t.props.mark.id() == Some(id);
    let t = doc.tracks.iter().position(own);
    let t = t.ok_or("this track is gone")?;
    let all = doc.sides(t).into_iter();
    let Some(send) = send else {
        return Ok(all.map(|side| (side, None)).collect());
    };
    let sends = &doc.tracks[t].routing.sends;
    let n = sends.iter().position(|s| s.mark.id() == Some(send));
    let n = n.ok_or("this send is gone")?;
    let before = sends[..n].iter().filter(|s| s.bus == sends[n].bus).count();
    let slot = |side: usize| {
        let all = doc.tracks[side].routing.sends.iter().enumerate();
        let mut same = all.filter(|(_, s)| s.bus == sends[n].bus);
        same.nth(before).map(|(n, _)| (side, Some(n)))
    };
    Ok(all.filter_map(slot).collect())
}
impl Studio {
    pub(super) fn open_surround(&mut self) {
        self.surround.open = true;
    }
    /// Returns a key meant for the session.
    pub(super) fn surround_window(&mut self, ctx: &egui::Context, free: bool) -> Option<Action> {
        if !self.surround.open || self.doc.is_none() {
            self.stop_spin();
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
        self.surround.can_spin = self.spin_ready();
        self.surround.turns = self.surround.hold.as_ref().and_then(|h| h.turns(self));
        let mut own = std::mem::take(&mut self.surround);
        let (mut done, mut export) = (None, None);
        let (open, key) = window::show(ctx, &shell, |ui| {
            ui.add_enabled_ui(free, |ui| {
                egui::Frame::NONE.inner_margin(8).show(ui, |ui| {
                    // While something is written, that is not in the session yet.
                    if let Some(doc) = self.doc.as_ref().map(|d| self.riding.staged(d)) {
                        let doc = &doc;
                        let plays = self.playback.is_some() && !self.paused;
                        let device = self.ears.channels();
                        (done, export) = own.face(ui, doc, (self.cursor, plays), device);
                    }
                });
            });
        });
        own.open = open;
        let rides = std::mem::take(&mut own.rides);
        let source = own.source;
        let write_spin = own.write_spin.take();
        let press = own.press.take().filter(|_| open && free);
        self.surround = own;
        let mut told = self.hold_spin(press);
        if let Some(source) = source.filter(|_| !rides.is_empty()) {
            told = self.ride_room(source, &rides);
        }
        if tools::let_go(ctx) && !self.holding() {
            self.rest_mix();
        }
        if let Some(((id, send), new)) = done {
            told = self.arrange("Surround panner", |doc| {
                for (side, slot) in sides(doc, (id, send))? {
                    let track = &mut doc.tracks[side];
                    let to = match slot {
                        None => &mut track.props.surround,
                        Some(n) => &mut track.routing.sends[n].surround,
                    };
                    *to = Some(Box::new(new.clone()));
                }
                Ok(())
            });
        } else if let Some(source) = write_spin {
            let spin = self.surround.spin;
            let range = self.timeline_range();
            let busy = self.tape.live.is_some() || self.playback.is_some();
            told = self.arrange("Spin panner across selection", move |doc| {
                if busy {
                    return Err("Stop playback or recording before writing a spin".into());
                }
                spin.write(
                    doc,
                    source,
                    range.ok_or("Select a timeline range for Spin")?,
                )
            });
        } else if let Some(output) = export {
            told = self.export_surround(output);
        }
        if let Err(e) = told {
            self.status = format!("Error · {e}");
        }
        key
    }
    /// A hand moves these controls of a panner, as it does a pan: by themselves, or into
    /// the automation.
    fn ride_room(&mut self, source: Source, rides: &[(Axis, f32)]) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        for (side, slot) in sides(doc, source)? {
            let slot = slot.map(u8::try_from).transpose()?;
            let linked = self.surround.linked.contains(&source);
            // In Read, a channel following a line cannot be moved by hand.
            // Keep its partner in place as well, until both can move.
            let blocked = linked
                && rides.iter().any(|&(axis, _)| {
                    axis.channel_offset() && !self.is_loose(side, riding::What::Room(slot, axis))
                });
            for &(axis, spot) in rides {
                if !blocked || !axis.channel_offset() {
                    self.turn_control(side, riding::What::Room(slot, axis), spot)?;
                }
            }
        }
        self.mix();
        Ok(())
    }
    pub(super) fn renderer_menu(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = self.doc.as_ref() else { return };
        let mut request = None;
        if ui.button("Surround window…").clicked() {
            self.open_surround();
            ui.close();
            return;
        }
        ui.separator();
        if !doc.outputs.iter().any(|o| o.wide.is_some()) {
            ui.label("Add a surround output in Setup > I/O.");
        }
        for (output, path) in doc.outputs.iter().enumerate() {
            let Some(layout) = path.wide else { continue };
            ui.menu_button(format!("{} · {}", path.name, layout.name()), |ui| {
                for target in [Layout::Five, Layout::Seven, Layout::Dome] {
                    if ui.button(format!("Render to {}", target.name())).clicked() {
                        request = Some(Delivery {
                            output,
                            target: Some(target),
                        });
                        ui.close();
                    }
                }
            });
        }
        if let Some(request) = request
            && let Err(e) = self.export_surround(request)
        {
            self.status = format!("Error · {e}");
        }
    }
    fn export_surround(&mut self, Delivery { output, target }: Delivery) -> Result<()> {
        let suffix = target.map_or_else(
            || "ADM".to_owned(),
            |layout| format!("Render {}", layout.name()),
        );
        let folder = self.path.parent().unwrap_or(std::path::Path::new(""));
        let folder = folder.join("Bounced Files");
        let stem = self.path.file_stem().unwrap_or_default();
        let stem = stem.to_string_lossy().into_owned();
        let mut names = (1..).map(|n| match n {
            1 => format!("{stem} {suffix}"),
            n => format!("{stem} {suffix} {n}"),
        });
        let free = |n: &String| !folder.join(format!("{n}.wav")).exists();
        let options = Mixdown {
            sources: vec![MixSource::Output(output)],
            range: self.timeline_range().filter(|r| !r.is_empty()),
            name: names.find(free).ok_or("no name left")?,
            folder,
            format: Format::Interleaved,
            depth: Depth::Int24,
            flac: false,
            stems: false,
            rate: None,
        };
        let title = if target.is_some() {
            "Render Objects"
        } else {
            "ADM BWF"
        };
        self.render(title, move |doc, path, pool, reserved, watch| {
            let files = match target {
                Some(layout) => {
                    doc.render_objects(path, pool, &options, layout, reserved, watch)?
                }
                None => doc.export_adm(path, pool, &options, reserved, watch)?,
            };
            Ok(Committed {
                files,
                ..Default::default()
            })
        })
    }
}
impl Window {
    /// Returns what has another place, and the requested output file.
    fn face(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Session,
        now: (u64, bool),
        device: Option<usize>,
    ) -> (Option<(Source, Surround)>, Option<Delivery>) {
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
                    export = adm.clicked().then_some(Delivery{output:i,target:None});
                    ui.menu_button("Render Objects…", |ui| {
                        for target in [Layout::Five,Layout::Seven,Layout::Dome] {
                            if ui.button(target.name()).clicked() {
                                export = Some(Delivery{output:i,target:Some(target)});
                                ui.close();
                            }
                        }
                    }).response.on_hover_text("Mix the bed and moving objects to a 24-bit speaker WAV in Bounced Files");
                }
            });
            ui.separator();
            ui.vertical(|ui| done = self.panner(ui,doc,name,layout,now));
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
    fn macro_drag(
        &mut self,
        ui: &mut egui::Ui,
        source: Source,
        live: &Surround,
    ) -> Option<(Motion, f32)> {
        let scale = self.channel.is_some();
        let (name, hint) = if scale {
            (
                "↔ Spread Together",
                "Drag horizontally to adjust Width, Depth scale and Height scale by the same percentage points.",
            )
        } else {
            (
                "↔ Orbit",
                "Drag horizontally to rotate the anchor around the center and turn Yaw with it.",
            )
        };
        let handle = egui::Button::new(name).sense(egui::Sense::drag());
        let drag = ui
            .add(handle)
            .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
            .on_hover_text(hint);
        if drag.drag_started() {
            let start = ui.input(|i| i.pointer.press_origin())?;
            self.motion = Some((source, Motion::start(live, scale), start.x));
        }
        let (id, motion, start) = self.motion?;
        if source != id || !(drag.dragged() || drag.drag_stopped()) {
            return None;
        }
        let end = drag
            .interact_pointer_pos()
            .or_else(|| ui.input(|i| i.pointer.interact_pos()))?;
        Some((motion, end.x - start))
    }
    fn panner(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Session,
        name: &str,
        layout: Layout,
        (cursor, plays): (u64, bool),
    ) -> Option<(Source, Surround)> {
        // One side of a pair stands for both.
        let tracks = (0..doc.tracks.len())
            .filter(|t| doc.tracks[*t].can_anchor() && doc.is_active(*t))
            .filter(|t| doc.sides(*t).first() == Some(t));
        let ways = tracks.flat_map(|t| {
            let (own, id) = (&doc.tracks[t], doc.tracks[t].props.mark.id());
            let off = own.is_automation_off();
            let bed = own.routing.wide;
            let stereo = bed.is_none() && own.pan.is_none_or(|p| p.right.is_some());
            let plays = own.routing.output.as_deref() == Some(name);
            let sends = own.routing.sends.iter().enumerate();
            let sends = sends.filter(|(_, s)| s.bus == name);
            let sends = sends.filter_map(move |(n, s)| {
                let title = format!("{} · Send {}", own.name, n + 1);
                Some((
                    (id?, Some(s.mark.id()?)),
                    title,
                    s.surround.as_deref(),
                    off,
                    stereo,
                    bed,
                ))
            });
            let place = own.props.surround.as_deref();
            let track = id.filter(|_| plays);
            let track = track.map(|id| ((id, None), own.name.clone(), place, off, stereo, bed));
            track.into_iter().chain(sends)
        });
        let ways = ways.collect::<Vec<_>>();
        let known = ways.iter().find(|w| Some(w.0) == self.source);
        let Some((own_id, title, now, off, stereo, bed)) = known.or(ways.first()) else {
            self.forget();
            ui.label("No track plays or sends into it.");
            return None;
        };
        let (own_id, off) = (*own_id, *off);
        self.source = Some(own_id);
        egui::ComboBox::from_id_salt("surround track")
            .width(200.)
            .selected_text(title)
            .show_ui(ui, |ui| {
                for (id, title, ..) in &ways {
                    ui.selectable_value(&mut self.source, Some(*id), title);
                }
            });
        // Without its track, or a place there, what was begun is over.
        let draft = self.draft.take().filter(|d| d.0 == own_id);
        let Some(now) = *now else {
            if let Some(input) = bed {
                ui.label(format!("{} · Direct speaker mapping", input.name()));
                return ui
                    .button("Place Bus")
                    .clicked()
                    .then(|| (own_id, Surround::bed()));
            }
            ui.label("This plays on the front pair.");
            let place = ui.button("Place It");
            return place.clicked().then(|| (own_id, Surround::default()));
        };
        if bed.is_some() && !now.bed_anchor {
            ui.label("Direct speaker mapping");
            return ui.button("Place Bus").clicked().then(|| {
                let mut next = now.clone();
                next.bed_anchor = true;
                (own_id, next)
            });
        }
        let mut own = draft.map_or_else(|| now.clone(), |d| d.1);
        // With its automation off it stands where it was set, and its points rest.
        let mut live = if off { own.held() } else { own.now(cursor) };
        if let (Some(hold), Some(turns)) = (&self.hold, self.turns) {
            hold.draw(own_id, turns, &mut live);
        }
        let mut at = live.at;
        let mut offsets = live.offsets;
        let (mut spread, mut depth_scale, mut height_scale) =
            (live.spread, live.depth_scale, live.height_scale);
        let mut width = live.width;
        let (mut yaw, mut roll, mut pitch) = (live.yaw, live.roll, live.pitch);
        let mut levels = [live.center, live.lfe];
        let mut rides = Vec::new();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view, View::Top, "Top");
            ui.selectable_value(&mut self.view, View::Rear, "Rear");
            if let Some(input) = bed {
                ui.label(format!("{} anchor", input.name()));
                if ui
                    .button("Direct")
                    .on_hover_text(
                        "Return to the fixed speaker map and retain the anchor settings.",
                    )
                    .clicked()
                {
                    own.bed_anchor = false;
                }
            }
            if *stereo {
                ui.separator();
                ui.selectable_value(&mut self.channel, None, "Anchor");
                ui.selectable_value(&mut self.channel, Some(0), "L");
                ui.selectable_value(&mut self.channel, Some(1), "R");
                if self.channel.is_some() {
                    let mut link = self.linked.contains(&own_id);
                    if ui
                        .checkbox(&mut link, "Link L/R")
                        .on_hover_text("Mirror X and move Y and Z together on this panner.")
                        .changed()
                    {
                        if link {
                            self.linked.insert(own_id);
                        } else {
                            self.linked.remove(&own_id);
                        }
                    }
                }
            } else {
                self.channel = None;
            }
        });
        if bed.is_some() && !own.bed_anchor {
            return Some((own_id, own));
        }
        let axes = match self.channel {
            Some(n) => OFFSETS[n],
            None => [Axis::Front, Axis::Depth, Axis::Height],
        };
        let mut moving = None;
        ui.horizontal_top(|ui| {
            let (pad, touch) =
                ui.allocate_exact_size(vec2(130., 130.), egui::Sense::click_and_drag());
            ui.painter().rect_filled(pad, 2., WELL);
            let thin = Stroke::new(1_f32, LABEL.gamma_multiply(0.4));
            ui.painter().vline(pad.center().x, pad.y_range(), thin);
            ui.painter().hline(pad.x_range(), pad.center().y, thin);
            if let Some(mouse) = touch.interact_pointer_pos()
                && (touch.dragged() || touch.clicked())
            {
                let (start, keys) =
                    ui.input(|i| (i.pointer.press_origin().unwrap_or(mouse), i.modifiers));
                let point = |pos: egui::Pos2| {
                    vec2(
                        (pos.x - pad.left()) / pad.width(),
                        (pad.bottom() - pos.y) / pad.height(),
                    )
                };
                let view = self.view;
                let grip = self.grip.get_or_insert_with(|| Grip {
                    origin: view.point(at),
                    start: point(start),
                    horizontal: None,
                });
                grip.move_to(view, point(mouse), keys, &mut at, &mut rides);
            }
            if !touch.dragged() {
                self.grip = None;
            }
            touch.on_hover_text(
                "Shift locks the first direction. Ctrl or Command moves in fine steps.",
            );
            let spot = self.view.point(at);
            let spot = pos2(
                pad.left() + spot.x * pad.width(),
                pad.bottom() - spot.y * pad.height(),
            );
            if let Some(input) = bed {
                for speaker in input.speakers() {
                    if let Some(point) = speaker.position() {
                        let pos = self.view.point(live.bed_position(at, point));
                        let pos = pos2(
                            pad.left() + pos.x * pad.width(),
                            pad.bottom() - pos.y * pad.height(),
                        );
                        text(ui, pos, Align2::CENTER_CENTER, 10., LABEL, speaker.name);
                    }
                }
            } else if *stereo && live.spread > 0. {
                for (side, label) in [(-1., "L"), (1., "R")] {
                    let p = self.view.point(live.side(at, side));
                    let pos = pos2(
                        pad.left() + p.x * pad.width(),
                        pad.bottom() - p.y * pad.height(),
                    );
                    ui.painter().line_segment([spot, pos], thin);
                    if (pos - spot).length() > 10. {
                        let pos = pad.shrink(7.).clamp(pos);
                        text(ui, pos, Align2::CENTER_CENTER, 11., LABEL, label);
                    }
                }
            }
            ui.painter().circle_filled(spot, 5., ACCENT);
            ui.vertical(|ui| {
                ui.label("Snap to speaker");
                let mut column = 0usize;
                egui::Grid::new("snap speakers")
                    .num_columns(3)
                    .show(ui, |ui| {
                        for name in PANEL {
                            let Some(speaker) = layout.speakers().iter().find(|s| s.name == name)
                            else {
                                continue;
                            };
                            let Some(place) = speaker.position() else {
                                continue;
                            };
                            let button = egui::Button::new(name).selected(at == place);
                            if ui.add_sized([35., 19.], button).clicked() {
                                at = place;
                                rides.extend([Axis::Front, Axis::Depth, Axis::Height]);
                            }
                            column += 1;
                            if column.is_multiple_of(3) {
                                ui.end_row();
                            }
                        }
                    });
                if *stereo {
                    moving = self.macro_drag(ui, own_id, &live);
                }
            });
        });
        if moving.is_none() {
            self.motion = None;
        }
        let mut settled = false;
        egui::Grid::new("surround panner").show(ui, |ui| {
            let row = |ui: &mut egui::Ui, name: &str, value: &mut f32, from: f32| {
                let label = ui.label(name);
                let (scale, to, suffix) = if from == -180. {
                    (1., 180., "°")
                } else {
                    (100., 100., " %")
                };
                let mut shown = *value * scale;
                let slider = egui::Slider::new(&mut shown, from..=to).suffix(suffix);
                let slider = ui.add(slider.fixed_decimals(0)).labelled_by(label.id);
                ui.end_row();
                // It also rounds what it shows, which is no change by anybody.
                let same = shown.round() == (*value * scale).round();
                let changed = slider.changed() && (slider.dragged() || !same);
                if changed {
                    *value = shown / scale;
                }
                let ends = slider.drag_stopped() || changed && !slider.dragged();
                (changed || slider.dragged(), ends)
            };
            let mut control = |axis: Axis, name: &str, value: &mut f32, from: f32| {
                let (moving, ended) = row(ui, name, value, from);
                rides.extend(moving.then_some(axis));
                settled |= ended;
            };
            if let Some(channel) = self.channel {
                for ((axis, label), v) in axes
                    .into_iter()
                    .zip(["Offset X", "Offset Y", "Offset Z"])
                    .zip(&mut offsets[channel])
                {
                    control(axis, label, v, -100.);
                }
                control(Axis::Spread, "Spread", &mut spread, 0.);
                control(Axis::Width, "Width", &mut width, 0.);
                control(Axis::DepthScale, "Depth scale", &mut depth_scale, 0.);
                control(Axis::HeightScale, "Height scale", &mut height_scale, 0.);
            } else {
                control(Axis::Front, "Left/Right", &mut at.x, -100.);
                control(Axis::Depth, "Front/Rear", &mut at.y, -100.);
                control(Axis::Height, "Height", &mut at.z, 0.);
                control(Axis::Center, "Center %", &mut levels[0], 0.);
                if bed.is_none() {
                    control(Axis::Lfe, "LFE", &mut levels[1], 0.);
                }
                control(Axis::Width, "Width", &mut width, 0.);
                if bed.is_some() {
                    control(Axis::Spread, "Spread", &mut spread, 0.);
                    control(Axis::DepthScale, "Depth scale", &mut depth_scale, 0.);
                    control(Axis::HeightScale, "Height scale", &mut height_scale, 0.);
                }
                if *stereo || bed.is_some() {
                    control(Axis::Yaw, "Yaw", &mut yaw, -180.);
                    control(Axis::Roll, "Roll", &mut roll, -180.);
                    control(Axis::Pitch, "Pitch", &mut pitch, -180.);
                }
            }
        });
        let mut to = Surround {
            at,
            offsets,
            spread,
            depth_scale,
            height_scale,
            center: levels[0],
            lfe: levels[1],
            width,
            yaw,
            roll,
            pitch,
            ..live.clone()
        };
        if let Some((motion, delta)) = moving {
            rides.extend(motion.apply(delta, &mut to));
        }
        self.pair_offsets(own_id, &live, &mut to, &mut rides);
        let rides = rides.into_iter().map(|a| (a, to.spot(a)));
        if plays || off || !own.is_ridden() {
            self.rides = rides.collect();
        } else {
            // What moves over time gets a point where the cursor stands.
            for (axis, spot) in rides {
                match own.suspended.contains(&axis) || own.line(axis).is_empty() {
                    true => own.set_spot(axis, spot),
                    false => own.keep(axis, cursor, spot),
                }
            }
            settled |= tools::let_go(ui.ctx());
        }
        ui.horizontal(|ui| {
            // Only what plays into an output can be one in its file.
            if bed.is_none() && own_id.1.is_none() && matches!(self.chosen, Some(WideStrips::Output(_))) {
                let mut object = live.object;
                let button = ui.checkbox(&mut object, "Object");
                if button.on_hover_text("Write to the Object/Bus lane with OBJ/BUS enabled in the Automation window").changed() {
                    self.rides.push((Axis::Object, f32::from(u8::from(object))));
                }
            }
            if bed.is_some() {
                ui.label("LFE stays separate");
            }
            if *stereo || bed.is_some() {
                let audition = self.can_spin && spin::can_hold(doc, own_id, self.spin);
                let (write, press) = self.spin.menu(ui, !off && !plays, audition);
                self.press = press.map(|start| (own_id, start));
                if write {
                    self.write_spin = Some(own_id);
                }
            }
            let point = ui.add_enabled(!off, egui::Button::new("Set Point"));
            let point = point.on_hover_text(
                "Keeps this place at the cursor. From the first point on, moves while it stands still count at the cursor",
            );
            if point.clicked() {
                let other = self.channel.filter(|_| self.linked.contains(&own_id)).map(|n| OFFSETS[1-n]);
                for axis in axes.into_iter().chain(other.into_iter().flatten()) {
                    if !own.suspended.contains(&axis) { own.keep(axis, cursor, to.spot(axis)); }
                }
                settled = true;
            }
            let any = !off && own.is_ridden();
            let clear = ui.add_enabled(any, egui::Button::new("Clear Points"));
            if clear.clicked() {
                let object = own.line(Axis::Object);
                own = Surround{object:own.object,..live.clone()};
                if !object.is_empty() {own.set_line(Axis::Object,object);}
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
