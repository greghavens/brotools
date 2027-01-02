//! The mixer. Strips show the same tracks as the timeline, from the inserts at
//! the top to the fader and its meter at the bottom.
use super::*;
use brotools_engine::{
    Control as Knob, Kind, PanSide, Part, Send as BusSend, Track, plugins::MAX_INSERTS,
};
use skin::*;
use std::collections::BTreeSet;
use tracks::Ask;

const STRIP: f32 = 79.;
const NARROW: f32 = 49.;
/// Slots stand in groups of five, A-E and F-J.
const BANK: usize = 5;
const RACK: f32 = 107.;
const PATHS: f32 = 54.;
const MAIN: f32 = 519.;
/// What the fader and its meter take of that.
const THROW: f32 = 250.;
/// The colour along the top.
const COLOR: f32 = 11.;
/// The engine takes gains up to 4, a hair above 12 dB.
const LOUDEST: f32 = 4.;
/// Meters begin here and end at full scale.
const FLOOR: f32 = 60.;

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum View {
    #[default]
    Edit,
    Mix,
}

/// Which parts of the strips are open.
pub(super) struct Show {
    pub inserts: bool,
    /// Every bank after the first.
    pub more_inserts: bool,
    pub sends: bool,
    pub more_sends: bool,
    pub io: bool,
    pub delays: bool,
    pub saturation: bool,
    pub faders: bool,
    pub narrow: bool,
}
impl Default for Show {
    fn default() -> Self {
        Self {
            inserts: true,
            more_inserts: false,
            sends: true,
            more_sends: false,
            io: true,
            delays: false,
            saturation: false,
            faders: true,
            narrow: false,
        }
    }
}
impl Show {
    fn wide(&self) -> f32 {
        if self.narrow { NARROW } else { STRIP }
    }
    /// The banks to show of so many, which are at least one.
    fn banks(first: bool, more: bool, count: usize) -> std::ops::Range<usize> {
        let from = usize::from(!first);
        let to = if more { count.max(2) } else { 1 };
        from..to.max(from)
    }
}

/// Where a gain sits along the fader, from 0 to 1. The throw widens towards the
/// top, as on a console, and leaves most of it to the levels people mix at.
pub(super) fn throw(gain: f32) -> f32 {
    if gain <= 0. {
        return 0.;
    }
    let law = (6. * gain.log2() + 192.) / 204.;
    law.max(0.).powi(8).min(1.)
}
pub(super) fn gain_at(throw: f32) -> f32 {
    if throw <= 0. {
        return 0.;
    }
    let gain = 2f32.powf((throw.min(1.).powf(0.125) * 204. - 192.) / 6.);
    // Far below hearing, the fader is closed.
    if gain < 1e-5 { 0. } else { gain.min(LOUDEST) }
}
fn decibels(gain: f32) -> f32 {
    20. * gain.log10()
}
pub(super) fn written(gain: f32) -> String {
    match gain {
        g if g <= 0. => "-∞".into(),
        g => {
            let shown = (decibels(g) * 10.).round() / 10.;
            // No minus sign in front of zero.
            format!("{:+.1}", shown + 0.).replace("+0.0", "0.0")
        }
    }
}
fn understood(text: &str) -> Option<f32> {
    let text = text.trim().trim_end_matches("dB").trim();
    if text.starts_with("-∞") || text.eq_ignore_ascii_case("-inf") {
        return Some(0.);
    }
    let level = text.replace(',', ".").parse::<f32>().ok()?;
    let gain = 10f32.powf(level / 20.);
    (!gain.is_nan()).then(|| gain.min(LOUDEST))
}

/// What the meters show. Bars fall slowly, and the light stays on.
#[derive(Clone, Copy, Default)]
pub(super) struct Meter {
    pub saturation: f32,
    /// Ahead of the fader, then behind it.
    pub level: [[f32; 2]; 2],
    pub clipped: bool,
    /// The loudest moment behind the fader since the lights were put out.
    peak: f32,
    /// When that was.
    loud: Option<Instant>,
    /// When it clipped last.
    lit: Option<Instant>,
}
impl Meter {
    /// What it heard last of the sound behind the fader.
    fn hold(&mut self, fresh: [f32; 2], how: usual::Lights) {
        let fresh = fresh.into_iter().fold(0., f32::max);
        let over = match (how.time(), self.loud) {
            (Some(after), Some(loud)) => loud.elapsed() >= after,
            (after, _) => after.is_some(),
        };
        if over || fresh >= self.peak {
            let bars = self.level[1].into_iter().fold(0., f32::max);
            self.peak = if over { bars } else { fresh };
            self.loud = Some(Instant::now());
        }
    }
}
/// What leaves through a send.
#[derive(Clone, Copy, Default)]
pub(super) struct SendMeter {
    pub level: [f32; 2],
    pub clipped: bool,
    pub lit: Option<Instant>,
}
/// Turns a light on for this peak.
fn light(on: &mut bool, lit: &mut Option<Instant>, peak: f32) {
    if peak >= 1. {
        (*on, *lit) = (true, Some(Instant::now()));
    }
}
impl SendMeter {
    fn hear(&mut self, fresh: [f32; 2], fall: f32) {
        for (bar, peak) in self.level.iter_mut().zip(fresh) {
            *bar = (*bar * fall).max(peak);
            if *bar < 1e-4 {
                *bar = 0.;
            }
            light(&mut self.clipped, &mut self.lit, peak);
        }
    }
}
#[derive(Default)]
pub(super) struct Meters {
    pub strips: Vec<Meter>,
    /// The sends of each of them.
    pub sends: Vec<Vec<SendMeter>>,
    /// Show what arrives at the fader instead of what leaves it.
    pub ahead: bool,
    /// What is sent to the device, and which sides clipped there.
    pub output: ([f32; 2], [bool; 2]),
    lit: [Option<Instant>; 2],
    /// How long the peaks of the strips stay.
    pub hold: usual::Lights,
}
impl Meters {
    /// Whether a peak has yet to fall.
    pub fn falls(&self) -> bool {
        self.hold.time().is_some() && self.strips.iter().any(|m| m.peak > 0.)
    }
    /// Puts out the lights that were on for so long, or none. Returns whether any
    /// has yet to go out.
    pub fn put_out(&mut self, after: Option<Duration>) -> bool {
        let Some(after) = after else { return false };
        let strips = self.strips.iter_mut().map(|m| (&mut m.clipped, m.lit));
        let sends = self.sends.iter_mut().flatten();
        let sends = sends.map(|m| (&mut m.clipped, m.lit));
        let output = self.output.1.iter_mut().zip(self.lit);
        let mut waits = false;
        for (on, lit) in strips.chain(sends).chain(output) {
            *on &= lit.is_some_and(|lit| lit.elapsed() < after);
            waits |= *on;
        }
        waits
    }
    /// The playback of the tracks in `other` is silent and not shown.
    pub fn listen(
        &mut self,
        mixer: Option<&brotools_engine::Mixer>,
        count: usize,
        other: &std::collections::BTreeSet<usize>,
    ) {
        self.strips.resize(count, Meter::default());
        for (i, meter) in self.strips.iter_mut().enumerate() {
            meter.saturation = mixer.map_or(0., |m| m.take_saturation(i));
            let mut fresh = mixer.map(|m| m.take_peaks(i)).unwrap_or_default();
            if other.contains(&i) {
                meter.saturation = 0.;
                fresh = Default::default();
            }
            let bars = meter.level.iter_mut().flatten();
            for (bar, peak) in bars.zip(fresh.into_iter().flatten()) {
                *bar = (*bar * 0.9).max(peak);
                if *bar < 1e-4 {
                    *bar = 0.;
                }
                light(&mut meter.clipped, &mut meter.lit, peak);
            }
            meter.hold(fresh[1], self.hold);
        }
    }
    /// The same for the sends that the session has. What the mixer does not know,
    /// as in a take, is silent, and so is what `other` tracks play.
    pub fn listen_sends(
        &mut self,
        mixer: Option<&brotools_engine::Mixer>,
        doc: Option<&Session>,
        other: &BTreeSet<usize>,
    ) {
        let tracks = doc.map_or(&[][..], |d| &d.tracks);
        self.sends.resize(tracks.len(), vec![]);
        for (i, (sends, track)) in self.sends.iter_mut().zip(tracks).enumerate() {
            sends.resize(track.routing.sends.len(), SendMeter::default());
            let fresh = mixer.map(|m| m.take_send_peaks(i));
            let mut fresh = fresh.into_iter().flatten();
            for meter in sends {
                let heard = fresh.next().filter(|_| !other.contains(&i));
                meter.hear(heard.unwrap_or_default(), 0.9);
            }
        }
    }
    /// The same as `feed` for what the input of a track sends.
    pub fn feed_sends(&mut self, i: usize, levels: Vec<(usize, [f32; 2])>) {
        for (n, new) in levels {
            if let Some(send) = self.sends.get_mut(i).and_then(|s| s.get_mut(n)) {
                send.hear(new, 1.);
            }
        }
    }
    /// Levels and lights go along with their sends. `places` has the new place of
    /// each track.
    pub fn follow_sends(&mut self, places: &[Option<usize>], old: &Session, new: &Session) {
        let was = std::mem::take(&mut self.sends);
        self.sends = vec![vec![]; new.tracks.len()];
        for ((meters, old), to) in was.iter().zip(&old.tracks).zip(places) {
            let Some((to, new)) = to.and_then(|n| Some((n, new.tracks.get(n)?))) else {
                continue;
            };
            let own = |send: &BusSend| {
                let id = send.mark.id()?;
                let mut all = old.routing.sends.iter();
                meters.get(all.position(|s| s.mark.id() == Some(id))?)
            };
            let sends = new.routing.sends.iter();
            self.sends[to] = sends.map(|s| own(s).copied().unwrap_or_default()).collect();
        }
    }
    /// Track > Clear All Clip Indicators.
    pub fn darken(&mut self) {
        for meter in &mut self.strips {
            (meter.clipped, meter.peak) = (false, 0.);
        }
        let sends = self.sends.iter_mut().flatten();
        sends.for_each(|s| s.clipped = false);
        self.output.1 = [false; 2];
    }
    /// The loudest samples sent to the device, or none without an open one.
    pub fn hear(&mut self, fresh: Option<[f32; 2]>) {
        let (level, clipped) = &mut self.output;
        let sides = level.iter_mut().zip(clipped).zip(&mut self.lit);
        for (((bar, clipped), lit), peak) in sides.zip(fresh.unwrap_or_default()) {
            *bar = (*bar * 0.9).max(peak);
            if *bar < 1e-4 || fresh.is_none() {
                *bar = 0.;
            }
            light(clipped, lit, peak);
        }
    }
    /// The input of a track that records takes the place of its playback.
    pub fn feed(&mut self, i: usize, levels: [[f32; 2]; 2]) {
        let Some(meter) = self.strips.get_mut(i) else {
            return;
        };
        let bars = meter.level.iter_mut().flatten();
        for (bar, peak) in bars.zip(levels.into_iter().flatten()) {
            *bar = bar.max(peak);
            light(&mut meter.clipped, &mut meter.lit, peak);
        }
        meter.hold(levels[1], self.hold);
    }
    /// A new stream starts with the lights off.
    pub fn clear(&mut self) {
        self.strips.clear();
        self.sends.clear();
        self.output = Default::default();
    }
}

/// A change to the wiring, as opposed to a level that moves while playing.
pub(super) enum Wire {
    Output(usize, Option<String>),
    Send(usize, String),
    /// A new auxiliary, and the track that sends to it.
    Bus(usize),
    NewAux(usize, Option<usize>, Option<String>),
    Change(usize, usize, BusSend),
    Unsend(usize, usize),
    Insert(usize, &'static str),
    /// A plug-in of others.
    Found(usize, Box<brotools_engine::plugins::Insert>),
    /// What a Master Fader is for.
    Path(usize, brotools_engine::MasterPath),
}

impl Wire {
    /// The same change on this track.
    pub fn on(self, i: usize) -> Self {
        match self {
            Self::Output(_, bus) => Self::Output(i, bus),
            Self::Send(_, bus) => Self::Send(i, bus),
            Self::Bus(_) => Self::Bus(i),
            Self::NewAux(_, slot, name) => Self::NewAux(i, slot, name),
            Self::Change(_, n, send) => Self::Change(i, n, send),
            Self::Unsend(_, n) => Self::Unsend(i, n),
            Self::Insert(_, id) => Self::Insert(i, id),
            Self::Found(_, new) => Self::Found(i, new),
            Self::Path(_, path) => Self::Path(i, path),
        }
    }
}

/// A send whose controls the mouse moves.
pub(super) struct Turning {
    track: usize,
    slot: usize,
    /// The controls that moved, on every track of the group by then, each with
    /// the session just before its first move.
    moved: Vec<(Session, BTreeSet<(usize, Knob)>)>,
}
impl Turning {
    fn new(track: usize, slot: usize) -> Self {
        let moved = vec![];
        Self { track, slot, moved }
    }
    /// These controls of tracks were set, from where this session has them.
    fn note(&mut self, before: &Session, mut fresh: BTreeSet<(usize, Knob)>) {
        for (old, known) in &self.moved {
            let places = solo::Solo::places(old, before);
            for &(i, control) in known {
                let place = places.get(i).copied().flatten();
                let what = place.and_then(|n| {
                    riding::What::of(control).after(&old.tracks[i], &before.tracks[n])
                });
                if let Some((place, knob)) = place.zip(what.and_then(riding::What::knob)) {
                    fresh.remove(&(place, knob));
                }
            }
        }
        if !fresh.is_empty() {
            self.moved.push((before.clone(), fresh));
        }
    }
    fn undo(&self, doc: &mut Session) {
        for (before, moved) in &self.moved {
            let places = solo::Solo::places(before, doc);
            for &(i, control) in moved {
                let place = places.get(i).copied().flatten();
                if let Some(track) = place.and_then(|n| doc.tracks.get_mut(n)) {
                    Self::undo_one(control, &before.tracks[i], track);
                }
            }
        }
    }
    /// The send may be in another slot by now.
    fn undo_one(control: Knob, old: &Track, track: &mut Track) {
        let from = riding::What::of(control);
        let Some(to) = from.after(old, track) else {
            return;
        };
        let send = to.slot().and_then(|n| track.routing.sends.get_mut(n));
        let was = from.slot().and_then(|n| old.routing.sends.get(n));
        if !send
            .zip(was)
            .is_some_and(|(send, was)| groups::put_back(control, was, send))
        {
            return;
        }
        let Some(to) = to.knob() else { return };
        // All other offsets stay, and in their order, as this is no change then.
        let mut now = std::mem::take(&mut track.props.over);
        now.retain(|o| o.0 != to);
        for own in &old.props.over {
            if own.0 == control {
                track.props.over.push((to, own.1));
            } else if let Some(at) = now.iter().position(|o| o.0 == own.0) {
                track.props.over.push(now.remove(at));
            }
        }
        track.props.over.append(&mut now);
    }
}

impl Studio {
    pub(super) fn mix_window(&mut self, ui: &mut egui::Ui) {
        let follows = self.follows();
        if self.mixer_show.delays {
            self.time_delays();
        }
        let Some(doc) = &self.doc else {
            return self.timeline(ui);
        };
        let banks = |f: fn(&Track) -> usize, most: usize| {
            let used = doc.tracks.iter().map(f).max().unwrap_or(0);
            // A free slot stays in reach for as long as one is allowed.
            (used + 1).min(most).div_ceil(BANK).max(1)
        };
        let show = &self.mixer_show;
        let mut saturation = if show.saturation {
            saturation_master(ui, doc, &self.meters).map(edits::Command::Saturation)
        } else {
            None
        };
        let wide = show.wide();
        let inserts = banks(|t| t.inserts.len(), MAX_INSERTS);
        let inserts = Show::banks(show.inserts, show.more_inserts, inserts);
        let sends = banks(|t| t.routing.sends.len(), usize::MAX);
        let sends = Show::banks(show.sends, show.more_sends, sends);
        let paths = paths::Names::of(doc);
        let slots = sends.start * BANK..sends.end * BANK;
        let high = COLOR
            + if show.saturation { SATURATION } else { 0. }
            + (inserts.len() + sends.len()) as f32 * RACK
            + sends::views::extra(&self.sends, slots)
            + if show.io { PATHS } else { 0. }
            + if show.delays { delay_view::HIGH } else { 0. }
            + if show.faders { MAIN } else { MAIN - THROW };
        let mut asked = None;
        let mut dark = None;
        let (chosen, folders) = (self.chosen(), board::Folders::new(doc));
        let picked = self.arm.picked_punch(doc, &chosen);
        let mut rows = Vec::new();
        let view = ui.max_rect();
        let pane = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let shown = (0..doc.tracks.len()).filter(|&i| board::seen(doc, i));
                let shown = shown.collect::<Vec<_>>();
                let size = vec2(wide * shown.len() as f32, high);
                let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                for (n, i) in shown.into_iter().enumerate() {
                    let track = &*self.riding.shown(doc, i, self.cursor);
                    let left = area.left() + n as f32 * wide;
                    let place = Rect::from_min_size(pos2(left, area.top()), vec2(wide, high));
                    if self.reveal == Some(i) {
                        self.reveal = None;
                        // Across only, or the strip's foot would come along.
                        let view = ui.clip_rect().y_range();
                        ui.scroll_to_rect(Rect::from_x_y_ranges(place.x_range(), view), None);
                    }
                    rows.push((i, place));
                    if !ui.is_rect_visible(place) {
                        continue;
                    }
                    let look = Strip {
                        doc,
                        track: i,
                        folders: &folders,
                        color: tracks::color(doc, i),
                        solo: self.solo.has(i),
                        momentary: self.solo.momentary,
                        safe: self.solo.safe(i, track),
                        arm: arm::Lamp {
                            hw_bypassed: self.pool.raw_inputs,
                            picked,
                            follows: follows == Some(i),
                            ..self.arm.displayed(
                                doc,
                                i,
                                self.io.width(true),
                                &self.tape,
                                self.preferences.usual.direct_style,
                            )
                        },
                        picked: chosen.contains(&i),
                        meter: self.meters.strips.get(i).copied().unwrap_or_default(),
                        ahead: self.meters.ahead,
                        show,
                        delay: self.delays.view(doc, i, self.preferences.delay_ms),
                        inserts: inserts.clone(),
                        sends: sends.clone(),
                        rack: sends::views::Rack {
                            track: i,
                            paths: &paths,
                            sends: &self.sends,
                            levels: self.meters.sends.get(i).map_or(&[], |s| s),
                            metered: !self.preferences.bare_sends,
                        },
                    };
                    let (ask, clear) = ui
                        .push_id(("strip", i), |ui| {
                            let mut channel = place;
                            if show.saturation {
                                if track.kind() == Kind::Audio
                                    && !doc.is_aside(i)
                                    && let Some(next) = saturation_strip(
                                        ui,
                                        place,
                                        track,
                                        doc.grouping.saturation,
                                        look.meter.saturation,
                                    )
                                {
                                    saturation = Some(edits::Command::StripSaturation(i, next));
                                }
                                channel.min.y += SATURATION;
                            }
                            strip(ui, channel, track, &look)
                        })
                        .inner;
                    if let Some(ask) = ask {
                        asked = Some((i, ask));
                    }
                    dark = clear.map(|alt| (i, alt)).or(dark);
                }
            });
        let area = pane.inner_rect;
        let mut right = area;
        right.min.x = rows
            .last()
            .map_or(area.left(), |(_, r)| r.right().max(area.left()));
        let mut below = area;
        below.max.x = right.left().min(area.right());
        if self.aux_in_space(ui, right, area.top(), "right")
            || self.aux_in_space(
                ui,
                below,
                rows.first().map_or(area.top(), |(_, r)| r.bottom()),
                "below",
            )
        {
            return;
        }
        self.drop_tracks(ui, view, &rows, true);
        if !ui.input(|i| i.pointer.primary_down()) {
            self.board.drag = None;
        }
        if dark.is_some_and(|(_, alt)| alt) {
            self.meters.darken();
        } else if let Some(meter) = dark.and_then(|(i, _)| self.meters.strips.get_mut(i)) {
            (meter.clipped, meter.peak) = (false, 0.);
        }
        if let Some(command) = saturation {
            self.action(command.into());
        }
        if let Some((i, ask)) = asked {
            self.answer_mouse(ui.ctx(), i, ask);
        }
        if tools::let_go(ui.ctx()) && !self.holding() {
            self.rest_mix();
        }
        self.release_faders(ui.ctx());
    }
    /// The window holds on to faders while a button is down.
    pub(super) fn release_faders(&mut self, ctx: &egui::Context) {
        // A button that is only pressed is no drag, and its click still counts.
        self.held = ctx.dragged_id().is_some();
        // Another drag may begin in the frame in which that one ends.
        if std::mem::take(&mut self.overtaken) && !tools::let_go(ctx) {
            ctx.stop_dragging();
        }
        // A hand on a control surface does not keep what the mouse has let go.
        let free = tools::let_go(ctx);
        self.sends.end_frame(free);
        if free {
            // A send may be held in a window of its own.
            if !self.sends.holding() {
                self.turning = None;
            }
            self.let_go(|hand, _| hand == riding::Hand::Window);
        } else if self.sends.gone() {
            // The button is still down, but no hand is on the send any more.
            self.let_go(|hand, _| hand == riding::Hand::Window);
        }
    }
    /// What a drag moved so far is gone. The control under the mouse does not
    /// set it again, and Escape does not bring back what was before it.
    pub(super) fn overtake(&mut self) {
        self.turning = None;
        self.overtaken = self.held;
        self.sends.overtake();
    }
    /// Escape gives up a send that is dragged, before any control hears of it.
    /// The one under the mouse may not be drawn any more.
    pub(super) fn heed_escape(&mut self, ctx: &egui::Context) {
        let given = tools::gives_up(ctx);
        if given.old {
            self.give_up_send();
        }
        self.sends.give_up(given);
    }
    /// Carries out what a control under the mouse asked for, unless its drag was
    /// overtaken.
    pub(super) fn answer_mouse(&mut self, ctx: &egui::Context, i: usize, ask: Ask) {
        if !self.overtaken || !matches!(ask, Ask::Mix(_) | Ask::Send(..) | Ask::Hold { .. }) {
            let old = self.riding.isolated;
            self.riding.isolated = start::exact(start::pressed_with(ctx), start::START);
            self.answer(i, ask);
            self.riding.isolated = old;
        }
    }
    /// Carries out what a track's controls asked for, in either window.
    pub(super) fn answer(&mut self, i: usize, ask: Ask) {
        let Some(doc) = &mut self.doc else { return };
        match ask {
            Ask::Touch(what) => self.touch(i, what),
            Ask::Hold {
                mut touched,
                origin,
                ask,
            } => {
                if self.sends.refuses() {
                    touched.clear();
                }
                if !self.sends.grip(!touched.is_empty(), origin) {
                    return;
                }
                for what in touched {
                    self.touch(i, what);
                }
                if let Some(ask) = ask {
                    self.answer(i, *ask);
                }
            }
            Ask::Expand { slot, bank } => self.flip_send(slot, bank),
            Ask::ClearSend { every: true, .. } => self.meters.darken(),
            Ask::ClearSend { slot, .. } => {
                let own = self.meters.sends.get_mut(i);
                if let Some(meter) = own.and_then(|s| s.get_mut(slot)) {
                    meter.clipped = false;
                }
            }
            Ask::SendMeters(on) => self.meter_sends(on),
            Ask::ReleasePreview => self.release_preview(i),
            Ask::Automation(mode) => {
                if let Err(e) = self.set_automation(i, mode) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Trim(on) => {
                if let Err(e) = self.set_trim(i, on) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Elastic(how) => {
                if let Err(e) = self.choose_elastic(i, how) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::RealTime(on) => {
                if let Err(e) = self.process_elastic(i, on) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Warps(on) => self.view_warps(i, on),
            Ask::Analysis(on) => self.marker_view(i, on, true),
            Ask::Timebase(to) => {
                let mut tracks = doc.edit_tracks(&[i].into());
                tracks.insert(i);
                let done = match to {
                    brotools_engine::Timebase::Samples => "The track goes by samples",
                    brotools_engine::Timebase::Ticks => "The track goes by bars and beats",
                };
                if let Err(e) = self.arrange(done, |doc| doc.set_timebase(&tracks, to)) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::View(what) => self.choose_track_view(i, what),
            Ask::Suspend(what, keys) => self.do_lanes(i, auto_lanes::Do::Suspend(what, keys)),
            Ask::PlugAutomation => {
                if let Err(e) = self.ask_automation(i) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Safe(part, on) => {
                if let Err(e) = self.set_safe(i, part, on) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Mix(mut next) => {
                let rack = next.inserts != doc.tracks[i].inserts;
                if next.gain != self.riding.fader(doc, i, self.cursor)
                    && let Err(e) = self.turn_volume(i, next.gain)
                {
                    self.status = format!("Error · {e}");
                }
                let Some(doc) = &self.doc else { return };
                let same = |a: &brotools_engine::Pan, b: &brotools_engine::Pan| {
                    a.right.is_some() == b.right.is_some() && a.center == b.center
                };
                let place = self.riding.place(doc, i, self.cursor);
                let moved = place.zip(next.pan).filter(|(a, b)| same(a, b));
                if let Some((was, to)) = moved.filter(|(a, b)| a != b)
                    && let Err(e) = self.turn_pan(i, was, to)
                {
                    self.status = format!("Error · {e}");
                }
                let Some(doc) = &self.doc else { return };
                let bare = doc.tracks[i].pan.is_none() && next.pan.is_none();
                if bare
                    && doc.tracks[i].balance != next.balance
                    && let Err(e) = self.turn_balance(i, next.balance)
                {
                    self.status = format!("Error · {e}");
                }
                let Some(doc) = &self.doc else { return };
                let on = next.mute;
                if on != self.riding.mute(doc, i, self.cursor)
                    && let Err(e) = self.press_mutes(on, |d| d.set_mute(i, on))
                {
                    self.status = format!("Error · {e}");
                }
                let Some(doc) = &mut self.doc else { return };
                // These are where they belong already, and have their step.
                let before = doc.clone();
                let now = groups::shown(doc, i);
                (next.gain, next.mute) = (now.gain, now.mute);
                if bare {
                    next.balance = now.balance;
                }
                if moved.is_some() {
                    next.pan = now.pan;
                }
                if let Err(e) = groups::set(doc, i, &next) {
                    self.status = format!("Error · {e}");
                }
                if *doc != before {
                    self.mix_before.get_or_insert(before);
                    self.recovery.changed();
                }
                if rack {
                    self.update_inserts();
                }
                self.mix();
            }
            Ask::Send(n, send) => {
                if let Err(e) = self.turn_send(i, n, send) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::MuteSends { slots, every, on } => {
                let tracks = match every {
                    true => doc.rows().collect(),
                    false => BTreeSet::from([i]),
                };
                if let Err(e) = self.mute_sends(&tracks, slots, on) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::BypassFrom { slot, every, on } => {
                let tracks = match every {
                    true => doc.rows().collect(),
                    false => BTreeSet::from([i]),
                };
                if let Err(e) = self.bypass_from(&tracks, slot, on) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Solo(how) => {
                self.solo.press_with(doc, i, how, self.riding.isolated);
                self.mix();
            }
            Ask::Arm(how) => self.arm(i, how),
            Ask::Source(choice) => self.choose_source(i, choice),
            Ask::Outlets(change) => self.change_outlets(i, change),
            Ask::Offset(value, field) => {
                self.delays.draft = Some(delay_view::Draft {
                    track: doc.tracks[i].props.mark.id(),
                    value,
                    ms: self.preferences.delay_ms,
                    field,
                });
            }
            Ask::Delay(to) => self.action(edits::Command::Delay(i, to).into()),
            Ask::MuteAll(mute) => {
                let all = |d: &mut Session| {
                    d.set_mutes(mute);
                    Ok(())
                };
                if let Err(e) = self.press_mutes(mute, all) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::High(size) => {
                self.heights.insert(i, size);
            }
            Ask::Every(size) => {
                self.heights = doc.rows().map(|n| (n, size)).collect();
            }
            Ask::Pick(held) => self.click_name(i, held),
            Ask::Drag => self.board.drag = Some(i),
            Ask::Track(board::Do::Render(press)) => self.press_render(i, press),
            Ask::Track(what) => self.track_do_on(i, what),
            Ask::Take(kind) => self.action(kind(i)),
            Ask::Rack(slot) => self.open_rack_at(i, slot),
            Ask::Another(slot) => {
                self.reveals();
                self.rack.beside(i, slot);
            }
            Ask::Panner(path, slot) => {
                if self.surround.focus(doc, i, path, slot).is_some() {
                    self.reveals();
                } else {
                    self.status = "This panner is unavailable".into();
                }
            }
            Ask::SendWindow(slot) => {
                self.reveals();
                self.sends.show(i, slot);
            }
            Ask::AnotherSend(slot) => {
                self.reveals();
                self.sends.beside(i, slot);
            }
            Ask::Routes => self.open_routes(routes::Page::Bus),
            Ask::Wire(Wire::NewAux(_, slot, None)) => self.ask_send_track(i, slot),
            Ask::Wire(wire) => {
                if let Err(e) = self.rewire(wire.on(i)) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Roll => self.open_midi_editor(i),
            Ask::Dock => self.dock_midi([i].into()),
            Ask::PropertiesWindow => self.editors.properties = Some(i),
            Ask::Properties(value) => {
                if let Err(e) = self.set_midi_properties(i, value, false) {
                    self.status = format!("Error · {e}");
                }
            }
            Ask::Score => self.open_score_editor(i),
            Ask::Curve => {
                let points = &doc.tracks[i].gain_points;
                self.gain_editor = Some(automation::GainEditor::new(i, points));
            }
        }
    }
    /// Moves the controls of a send and its group, which is heard at once.
    pub(super) fn turn_send(&mut self, i: usize, n: usize, send: BusSend) -> Result<()> {
        let before = self.doc.as_ref().ok_or("open a session")?;
        let own = before.tracks[i].routing.sends.get(n);
        let own = own.ok_or("this send is gone")?;
        let wired = |s: &BusSend| (s.bus.clone(), s.pre_fader);
        if wired(own) != wired(&send) {
            // The level and the pan are as they show, with their automation.
            let mut next = groups::resting(own);
            (next.bus, next.pre_fader) = (send.bus, send.pre_fader);
            return self.rewire(Wire::Change(i, n, next));
        }
        let mut next = before.clone();
        next.grouping.suspended |= self.riding.isolated;
        groups::set_send(&mut next, i, n, send.clone())?;
        before.check_frozen(&next)?;
        // It was turned from where its automation had it.
        let shown = self.riding.shown(before, i, self.cursor);
        let turned = groups::turned(&shown.routing.sends[n], &send, u8::try_from(n)?);
        for control in turned {
            let goal = match (control, send.pan) {
                (Knob::SendLevel(_), _) => Some(send.gain),
                (Knob::SendLeft(_), Some(pan)) => Some(pan.left),
                (_, pan) => pan.and_then(|p| p.right),
            };
            if let Some(goal) = goal {
                self.turn_one(i, n, control, goal)?;
            }
        }
        self.mix();
        Ok(())
    }
    /// One control of a send. Escape takes back what was simply set, and nothing
    /// that is written.
    fn turn_one(&mut self, i: usize, n: usize, control: Knob, goal: f32) -> Result<()> {
        let before = self.doc.clone().ok_or("open a session")?;
        let done = self.turn_control(i, riding::What::of(control), goal);
        let done = done.map(drop);
        let Some(doc) = self.doc.as_ref().filter(|d| **d != before) else {
            return done;
        };
        let all = before.followers(i, control.attribute()).into_iter();
        let set = |&k: &usize| {
            let own = |d: &Session| {
                (
                    d.tracks[k].routing.sends.get(n).cloned(),
                    d.tracks[k].props.over.clone(),
                )
            };
            own(doc) != own(&before) && !self.riding.is_held(k, riding::What::of(control))
        };
        let set = all
            .filter(set)
            .map(|k| (k, control))
            .collect::<BTreeSet<_>>();
        if !set.is_empty() {
            let same = self.turning.take().filter(|t| (t.track, t.slot) == (i, n));
            let mut turning = same.unwrap_or_else(|| Turning::new(i, n));
            turning.note(&before, set);
            self.turning = Some(turning);
        }
        done
    }
    /// The controls that the mouse has moved on this send and its group go back
    /// to before that. Whatever else was done meanwhile stays.
    pub(super) fn give_up_send(&mut self) {
        let (Some(doc), Some(turning)) = (&mut self.doc, self.turning.take()) else {
            return;
        };
        self.sends.overtake();
        // A step that still goes on takes it in. Otherwise an edit may have come
        // between and made a step of the move so far.
        if !self.history.is_open() {
            self.mix_before.get_or_insert_with(|| doc.clone());
        }
        turning.undo(doc);
        self.recovery.changed();
        self.mix();
    }
    /// Prepares the session with another wiring, as one undo step.
    /// This insert and all below it on these tracks, in one step.
    fn bypass_from(&mut self, tracks: &BTreeSet<usize>, slot: usize, on: bool) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.clone().ok_or("open a session")?;
        let mut next = before.clone();
        for &i in tracks {
            for n in slot..before.tracks[i].inserts.len() {
                // What is frozen stays as it was printed.
                if !before.tracks[i].holds_insert(n) {
                    next.set_bypass(i, n, on)?;
                }
            }
        }
        if next != before {
            self.doc = Some(next);
            self.mix_before.get_or_insert(before);
            self.recovery.changed();
            self.update_inserts();
            self.mix();
        }
        Ok(())
    }
    fn fill_insert(&mut self, track: usize, slot: usize, change: plugins::Change) -> Result<()> {
        if self.change_chain(track, change)? {
            self.show_strip_bank(true, slot);
        }
        Ok(())
    }
    pub(super) fn rewire(&mut self, wire: Wire) -> Result<()> {
        self.commit_pending_mix();
        let before = self.doc.as_ref().ok_or("open a session")?;
        let mut next = before.clone();
        let usual = self.preferences.usual;
        // The slot that is filled, which is the next free one.
        let filled = match &wire {
            Wire::Send(i, _) | Wire::Bus(i) | Wire::NewAux(i, None, _) => {
                Some(next.tracks[*i].routing.sends.len())
            }
            _ => None,
        };
        match wire {
            Wire::Insert(i, id) => {
                return self.fill_insert(i, next.tracks[i].inserts.len(), plugins::Change::Add(id));
            }
            Wire::Found(i, new) => {
                return self.fill_insert(
                    i,
                    next.tracks[i].inserts.len(),
                    plugins::Change::Found(None, new),
                );
            }
            Wire::Output(i, bus) => next.tracks[i].routing.output = bus,
            Wire::Path(i, path) => next.set_master_path(i, path)?,
            Wire::Send(i, bus) => {
                let send = usual.send(&next.tracks[i], next.pan_depth, bus);
                next.tracks[i].routing.sends.push(send);
            }
            Wire::NewAux(i, slot, name) => {
                let name = name.ok_or("name the new auxiliary")?;
                let name = name.trim();
                if name.is_empty()
                    || name.chars().any(char::is_control)
                    || next
                        .outputs
                        .iter()
                        .any(|o| o.name.eq_ignore_ascii_case(name))
                    || next
                        .tracks
                        .iter()
                        .any(|t| t.name.eq_ignore_ascii_case(name))
                {
                    return Err("choose a new, unused track name".into());
                }
                let source = next.tracks.get(i).ok_or("the source track is gone")?;
                if source.frozen.is_some() {
                    return Err("unfreeze the source track first".into());
                }
                if let Some(slot) = slot {
                    let send = next.tracks[i]
                        .routing
                        .sends
                        .get_mut(slot)
                        .ok_or("the send is gone")?;
                    if send.surround.is_some() {
                        return Err("a surround send needs a matching destination".into());
                    }
                    send.bus = name.into();
                } else {
                    let send = usual.send(source, next.pan_depth, name.into());
                    next.tracks[i].routing.sends.push(send);
                }
                next.tracks.push(Track::auxiliary(name.into()));
            }
            Wire::Bus(i) => {
                let taken = |name: &String| {
                    let mut outputs = next.outputs.iter();
                    next.tracks.iter().any(|t| t.name == *name) || outputs.any(|o| o.name == *name)
                };
                let mut names = (1..).map(|n| format!("Aux {n}"));
                let bus = names.find(|n| !taken(n)).ok_or("no name left")?;
                next.tracks.push(Track::auxiliary(bus.clone()));
                let send = usual.send(&next.tracks[i], next.pan_depth, bus);
                next.tracks[i].routing.sends.push(send);
            }
            Wire::Change(i, n, send) => groups::set_send(&mut next, i, n, send)?,
            Wire::Unsend(i, n) => {
                next.tracks[i].remove_send(n);
            }
        }
        let before = before.clone();
        self.refresh(next, self.path.clone(), self.pool.clone())?;
        self.history.record(before);
        if let Some(slot) = filled {
            self.show_strip_bank(false, slot);
        }
        Ok(())
    }
    // A newly filled slot may be in a bank that is closed.
    fn show_strip_bank(&mut self, insert: bool, slot: usize) {
        let (edit, mix) = (&mut self.show, &mut self.mixer_show);
        let open = match (self.view, insert, slot < BANK) {
            (View::Edit, true, true) => &mut edit.inserts,
            (View::Edit, true, false) => &mut edit.more_inserts,
            (View::Edit, false, true) => &mut edit.sends,
            (View::Edit, false, false) => &mut edit.more_sends,
            (View::Mix, true, true) => &mut mix.inserts,
            (View::Mix, true, false) => &mut mix.more_inserts,
            (View::Mix, false, true) => &mut mix.sends,
            (View::Mix, false, false) => &mut mix.more_sends,
        };
        *open = true;
    }
}

/// A volume in decibels, to drag or to type.
pub(super) fn decibel_field(gain: &mut f32) -> egui::DragValue<'_> {
    egui::DragValue::from_get_set(|new| {
        if let Some(level) = new {
            *gain = 10f32.powf(level as f32 / 20.).min(LOUDEST);
            if level <= -144. {
                *gain = 0.;
            }
        }
        f64::from(decibels(*gain).max(-144.))
    })
    .speed(0.1)
    .range(-144.0..=f64::from(decibels(LOUDEST)))
    .clamp_existing_to_range(false)
    .custom_formatter(|level, _| match level {
        l if l <= -144. => written(0.),
        l => written(10f32.powf(l as f32 / 20.)),
    })
    .custom_parser(|text| {
        let gain = understood(text)?;
        Some(f64::from(decibels(gain).max(-144.)))
    })
}
const SATURATION: f32 = 50.;
fn saturation_master(
    ui: &mut egui::Ui,
    doc: &Session,
    meters: &Meters,
) -> Option<brotools_engine::saturation::Master> {
    let current = doc.grouping.saturation;
    // Keep a slider drag local until release, then issue one undoable edit.
    let id = ui.id().with((
        "saturation drag",
        doc.tracks.first().and_then(|t| t.props.mark.id()),
    ));
    // Only carry the slider being dragged. Bypass and enable always come
    // from the latest document, even if changed with the keyboard.
    let draft = ui.ctx().data_mut(|d| d.remove_temp::<(bool, i8)>(id));
    let mut master = current;
    if let Some((drive, value)) = draft {
        if drive {
            master.drive = value;
        } else {
            master.tone = value;
        }
    }
    let mut dragging = None;
    let chosen = doc.chosen();
    let mut sum = 0.;
    let mut tracks = 0usize;
    for (i, t) in doc.tracks.iter().enumerate() {
        if t.kind() == Kind::Audio
            && doc.is_active(i)
            && (t.frozen.is_none() || !t.props.saturation.pre)
            && chosen[i]
        {
            tracks += 1;
            sum += meters.strips.get(i).map_or(0., |m| m.saturation);
        }
    }
    let mean = sum / tracks.max(1) as f32;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut master.enabled, "Mixer Saturation");
        let bypass = egui::Button::new("Bypass").selected(master.bypass);
        if ui.add(bypass).clicked() {
            master.bypass ^= true;
        }
        let help = "Left adds odd harmonics. Right also adds even harmonics. Center is dry.";
        let drive = ui
            .add(egui::Slider::new(&mut master.drive, -100..=100).text("Drive"))
            .on_hover_text(help);
        let tone = ui
            .add(egui::Slider::new(&mut master.tone, -100..=100).text("Tone"))
            .on_hover_text("Dark to bright");
        if drive.dragged() {
            dragging = Some((true, master.drive));
            master.drive = current.drive;
        } else if tone.dragged() {
            dragging = Some((false, master.tone));
            master.tone = current.tone;
        }
        let label = format!("Mean {:.2}%", 100. * mean);
        ui.add(
            egui::ProgressBar::new(mean.sqrt())
                .desired_width(105.)
                .text(label),
        )
        .on_hover_text("Mean sample change across active audio tracks, in % of full scale");
    });
    if let Some(drag) = dragging {
        ui.ctx().data_mut(|d| d.insert_temp(id, drag));
    }
    (master != current).then_some(master)
}
fn saturation_strip(
    ui: &mut egui::Ui,
    area: Rect,
    track: &Track,
    master: brotools_engine::saturation::Master,
    amount: f32,
) -> Option<brotools_engine::saturation::Channel> {
    let mut channel = track.props.saturation;
    let unlocked = track.frozen.is_none();
    let at = |y, h| Rect::from_min_size(area.min + vec2(4., y), vec2(area.width() - 8., h));
    let mut button = |y, name: &str, help: &str, lit: bool, color| {
        let rect = at(y, 16.);
        let clicked = key(
            ui,
            rect,
            skin::Key::new(name, help).enabled(unlocked).lit(lit, color),
        )
        .clicked();
        text(
            ui,
            rect.center(),
            Align2::CENTER_CENTER,
            10.,
            if unlocked { C::WHITE } else { LABEL },
            name,
        );
        clicked
    };
    let orange = if channel.bypass {
        ORANGE
    } else {
        C::from_rgb(108, 65, 23)
    };
    if button(
        2.,
        "BYP",
        "Bypass this audio track independently",
        channel.bypass || master.bypass,
        orange,
    ) {
        channel.bypass ^= true;
    }
    if button(
        21.,
        "PRE",
        "Process before inserts when lit, after them when off",
        channel.pre,
        PICKED,
    ) {
        channel.pre ^= true;
    }
    let mut meter = at(40., 6.);
    well(ui, meter);
    ui.interact(
        meter,
        ui.id().with("track saturation"),
        egui::Sense::hover(),
    )
    .on_hover_text(format!("Mean change {:.2}% of full scale", 100. * amount));
    meter.max.x = meter.left() + meter.width() * amount.sqrt().min(1.);
    ui.painter().rect_filled(meter, 1., NUMBER);
    (channel != track.props.saturation).then_some(channel)
}

/// What a strip shows besides its track.
struct Strip<'a> {
    doc: &'a Session,
    track: usize,
    folders: &'a board::Folders,
    color: C,
    solo: bool,
    momentary: bool,
    safe: bool,
    arm: arm::Lamp,
    picked: bool,
    meter: Meter,
    ahead: bool,
    show: &'a Show,
    delay: delay_view::View,
    inserts: std::ops::Range<usize>,
    sends: std::ops::Range<usize>,
    rack: sends::views::Rack<'a>,
}
/// One channel from top to bottom. Also tells whether to put out the light, and
/// whether all others too.
fn strip(
    ui: &mut egui::Ui,
    area: Rect,
    track: &Track,
    look: &Strip,
) -> (Option<Ask>, Option<bool>) {
    let mut ask = None;
    let left = area.left();
    let (wide, narrow) = (area.width(), look.show.narrow);
    // The width of a section and of the fields in it.
    let (part, slot) = (wide - 6., wide - 10.);
    let at = |top: f32, x: f32, h: f32, w: f32| {
        Rect::from_min_size(pos2(left + x, area.top() + top), vec2(w, h))
    };
    let p = ui.painter();
    p.rect_filled(area, 0., BAR);
    p.rect_filled(at(0., 1., COLOR - 1., wide - 2.), 0., look.color);
    p.vline(area.right() - 0.5, area.y_range(), Stroke::new(1_f32, EDGE));
    // A folder strip per level above the track's own color.
    let depth = look.doc.depth(look.track).min(4) as f32;
    p.hline(
        area.x_range(),
        area.top() + COLOR - 0.5,
        Stroke::new(depth, HEAD),
    );
    let kind = track.kind();
    let (folder, vca) = (kind == Kind::Folder, kind == Kind::Vca);
    let sounds = !folder && !vca;
    // It has no sends, no pan and no buttons.
    let master = kind == Kind::Master;
    let plain = sounds && !master;
    let mut y = COLOR;
    let head = |ui: &egui::Ui, top: f32, name: &str| {
        let place = at(top + 3., 3., 13., part);
        text(ui, place.center(), Align2::CENTER_CENTER, 9., LABEL, name);
    };
    let names = |kind: &str, bank: usize| {
        let first = bank * BANK;
        let kind = match (narrow, kind) {
            (false, kind) => kind,
            (true, "INSERTS") => "I",
            (true, _) => "S",
        };
        format!(
            "{kind} {}-{}",
            tracks::letter(first),
            tracks::letter(first + BANK - 1)
        )
    };
    for bank in look.inserts.clone() {
        ui.painter()
            .rect_filled(at(y + 2., 3., 103., part), 2., SHADE);
        head(ui, y, &names("INSERTS", bank));
        for n in 0..BANK {
            let place = at(y + 16. + 18. * n as f32, 5., 17., slot);
            if sounds {
                ask = tracks::insert(ui, place, track, bank * BANK + n).or(ask);
            }
        }
        y += RACK;
    }
    for bank in look.sends.clone() {
        let slots = bank * BANK..(bank + 1) * BANK;
        let high = RACK + sends::views::extra(look.rack.sends, slots.clone());
        ui.painter()
            .rect_filled(at(y + 2., 3., high - 4., part), 2., SHADE);
        head(ui, y, &names("SENDS", bank));
        if plain {
            let (first, bottom) = (at(y + 16., 5., 17., slot), area.top() + y + high);
            ask = look.rack.show(ui, first, slots, bottom, track).or(ask);
        }
        y += high;
    }
    if look.show.io {
        ui.painter()
            .rect_filled(at(y + 2., 3., 52., part), 2., SHADE);
        head(ui, y, "I / O");
        if sounds {
            let place = at(y + 17., 5., 17., slot);
            let source = plain.then_some(place);
            let choice = source
                .and_then(|place| arm::source(ui, place, look.doc, look.track, look.arm.width));
            ask = choice.map(Ask::Source).or(ask);
            ask = tracks::output(ui, at(y + 35., 5., 17., slot), track, look.rack.paths).or(ask);
        }
        if vca {
            let place = at(y + 17., 5., 17., slot);
            let act = groups::assignment(ui, place, look.doc, look.track);
            ask = act.map(Ask::Track).or(ask);
        }
        y += PATHS;
    }
    if look.show.delays {
        let place = at(y + 2., 3., delay_view::HIGH - 4., part);
        ui.painter().rect_filled(place, 2., SHADE);
        if sounds {
            let place = at(y + 9., 5., 44., slot);
            ask = delay_view::show(
                ui,
                place,
                &look.delay,
                track.props.delay,
                arm::records(track).then_some(look.arm),
            )
            .or(ask);
        }
        y += delay_view::HIGH;
    }

    ui.painter()
        .rect_filled(at(y + 2., 3., 33., part), 2., SHADE);
    head(ui, y, "AUTO");
    if !folder {
        ask = tracks::automated(ui, at(y + 16., 5., 17., slot), track, Some(Part::Output)).or(ask);
    }
    // Without the fader, what stands below it moves up.
    let (back, foot) = match look.show.faders {
        true => (475., 461.),
        false => (229., 215.),
    };
    ui.painter()
        .rect_filled(at(y + 37., 3., back, part), 2., SHADE);
    let group = at(y + 78., 6., 17., wide - 12.);
    let act = groups::indicator(ui, group, look.doc, look.track);
    ask = act.map(Ask::Track).or(ask);
    if plain || sounds && track.routing.wide.is_some() {
        ask = pans(ui, at(y + 98., 3., 65., part), track).or(ask);
    }
    if track.props.folder.is_some() {
        let place = at(y + 57., wide / 2. - 12.5, 17., 25.);
        ask = tracks::disclosure(ui, place, track, look.track).or(ask);
    }
    ask = tracks::switches(
        ui,
        {
            let (one, two, key) = match narrow {
                true => (4., 25., 20.),
                false => (10., 42., 28.),
            };
            [
                at(y + 166., two, 20., key),
                at(y + 166., one, 20., key),
                at(y + 191., one, 20., key),
                at(y + 191., two, 20., key),
            ]
        },
        track,
        (look.solo, look.safe, look.momentary),
        look.arm,
    )
    .or(ask);
    let mut gain = track.gain;
    let mut dark = None;
    if look.show.faders {
        let (cap, meter) = if narrow { (20., 19.) } else { (30., 40.) };
        if !folder {
            let held = fader(
                ui,
                at(y + 215., 3., 246., cap),
                &mut gain,
                track.props.automation.trim,
            );
            let what = riding::What::Volume;
            let view = ui
                .ctx()
                .read_response(ui.id().with("fader"))
                .and_then(|r| tracks::reveal_control(&r, track, what));
            if view.is_some() {
                gain = track.gain;
                ask = view;
            } else if held && !view_keys(ui) {
                ask = Some(Ask::Touch(what));
            }
        }
        // That of a Master Fader is always behind it.
        let bars = look.meter.level[usize::from(!look.ahead || master)];
        let place = at(y + 218., 3. + cap, 234., meter);
        dark = show_meter(ui, place, bars, [look.meter.clipped; 2]);
        if let Some(press) = ui.ctx().read_response(ui.id().with("meter")) {
            ask = sends::views::meter_menu(&press, look.rack.metered).or(ask);
        }
    }
    let row = at(y + foot, 5., 17., slot);
    ui.painter().rect_filled(row, 2., WELL);
    ui.scope(|ui| {
        tracks::numbers(ui);
        if folder {
            return;
        }
        let place = Rect::from_min_size(row.min, vec2(35., 17.));
        let press = ui
            .put(place, decibel_field(&mut gain))
            .on_hover_text("Volume");
        if let Some(view) = tracks::reveal_control(&press, track, riding::What::Volume) {
            gain = track.gain;
            ask = Some(view);
        }
    });
    if !narrow {
        let peak = Rect::from_min_max(pos2(row.left() + 36., row.top()), row.max);
        let touch = ui.interact(peak, ui.id().with("peak"), egui::Sense::click());
        let shown = written(look.meter.peak);
        let ink = if look.meter.clipped { RED } else { NUMBER };
        text(ui, peak.center(), Align2::CENTER_CENTER, 10., ink, &shown);
        let touch = touch.on_hover_text("Peak level · click to clear");
        dark = cleared(&touch).or(dark);
    }
    let kind = at(y + foot + 20., wide - 22., 15., 16.);
    icons::mark(ui, kind, tracks::art(track), LABEL);
    let press = tracks::name(ui, at(y + foot + 39., 3., 15., part), track, look.picked);
    ask = tracks::named(&press, track, look.folders).or(ask);
    if !look.doc.is_active(look.track) {
        ui.painter().rect_filled(area, 0., BAR.gamma_multiply(0.55));
    }
    if gain != track.gain {
        ask = Some(Ask::Mix(Box::new(Track {
            gain,
            ..track.clone()
        })));
    }
    (ask, dark)
}
pub(super) fn view_keys(ui: &egui::Ui) -> bool {
    start::exact(
        start::pressed_with(ui.ctx()),
        egui::Modifiers::COMMAND | start::START,
    )
}
/// One knob, or one for each side, with their positions in numbers below.
fn pans(ui: &mut egui::Ui, area: Rect, track: &Track) -> Option<Ask> {
    if let Some(wide) = track.routing.wide {
        // All of its channels keep their places.
        text(
            ui,
            area.center(),
            Align2::CENTER_CENTER,
            12.,
            LABEL,
            wide.name(),
        );
        return None;
    }
    let (mut balance, mut pan) = (track.balance, track.pan);
    let mut split = brotools_engine::Pan {
        left: balance,
        right: None,
        center: 0.,
    };
    let sides = pan.as_mut().unwrap_or(&mut split);
    let both = sides.right.is_some();
    let narrow = area.width() < 60.;
    // Two knobs side by side are small in a narrow strip.
    let (size, top) = match narrow && both {
        true => (20., 12.),
        false => (36., 5.),
    };
    let knob = |x: f32| Rect::from_min_size(area.min + vec2(x, top), vec2(size, size));
    let field = Rect::from_min_size(area.min + vec2(2., 47.), vec2(area.width() - 4., 16.));
    let mut held = None;
    let mut view = None;
    // Their numbers have no room and stand in the hints instead.
    let written = !(narrow && both);
    if written {
        ui.painter().rect_filled(field, 2., WELL);
    }
    ui.scope(|ui| {
        tracks::numbers(ui);
        let on = dial(
            ui,
            knob(match (both, narrow) {
                (true, true) => 1.,
                (true, false) => 0.,
                (false, _) => (area.width() - size) / 2.,
            }),
            "Pan",
            &mut sides.left,
        );
        held = on.then_some(PanSide::Left);
        let mut reveal = |response: egui::Response, side| {
            view =
                tracks::reveal_control(&response, track, riding::What::Pan(side)).or(view.take());
        };
        if let Some(r) = ui.ctx().read_response(ui.id().with("Pan")) {
            reveal(r, PanSide::Left);
        }
        let half = vec2(if both { 34. } else { field.width() }, 16.);
        let place = Rect::from_min_size(field.min, half);
        if written {
            reveal(
                ui.put(place, tracks::pan_field(&mut sides.left)),
                PanSide::Left,
            );
        }
        if let Some(right) = &mut sides.right {
            let on = dial(ui, knob(if narrow { 22. } else { 37. }), "Right pan", right);
            held = held.or(on.then_some(PanSide::Right));
            if let Some(r) = ui.ctx().read_response(ui.id().with("Right pan")) {
                reveal(r, PanSide::Right);
            }
            let place = place.translate(vec2(35., 0.));
            if written {
                reveal(ui.put(place, tracks::pan_field(right)), PanSide::Right);
            }
        }
    });
    if view.is_some() {
        return view;
    }
    if pan.is_none() {
        balance = split.left;
    }
    if (balance, pan) != (track.balance, track.pan) {
        return Some(Ask::Mix(Box::new(Track {
            balance,
            pan,
            ..track.clone()
        })));
    }
    // Automation gives way to a hand that rests on a knob.
    held.filter(|_| !view_keys(ui))
        .map(|side| Ask::Touch(riding::What::Pan(side)))
}
/// Returns whether a button is down on it.
pub(super) fn dial(ui: &mut egui::Ui, at: Rect, name: &str, value: &mut f32) -> bool {
    let touch = ui.interact(at, ui.id().with(name), egui::Sense::click_and_drag());
    let on = ui.is_enabled();
    touch.widget_info(|| egui::WidgetInfo::slider(on, f64::from(*value), name));
    if touch.double_clicked() || touch.clicked() && window::click_keys(&touch).alt {
        *value = 0.;
    } else if touch.dragged() {
        let moved = touch.drag_delta();
        let speed = match ui.input(|i| i.modifiers.command) {
            true => 0.002,
            false => 0.01,
        };
        *value = (*value + (moved.x - moved.y) * speed).clamp(-1., 1.);
    }
    let lit = touch.hovered() || touch.dragged();
    let held = touch.is_pointer_button_down_on();
    let touch = touch.on_hover_text(format!(
        "{name} {} · drag to pan, double-click for the center",
        tracks::pan_text(*value)
    ));
    let p = ui.painter();
    let (middle, size) = (touch.rect.center(), at.width() / 2. - 5.);
    // Three quarters of a turn, as on hardware.
    let turn = |v: f32| (v * 0.75 - 0.5) * std::f32::consts::PI;
    let on = |v: f32, far: f32| middle + egui::Vec2::angled(turn(v)) * far;
    let arc = |from: f32, to: f32| {
        let points = (0..=24).map(|n| on(from + (to - from) * n as f32 / 24., size + 3.));
        points.collect::<Vec<_>>()
    };
    p.add(egui::Shape::line(arc(-1., 1.), Stroke::new(2_f32, EDGE)));
    p.add(egui::Shape::line(
        arc(0., *value),
        Stroke::new(2_f32, NUMBER),
    ));
    p.circle_filled(middle, size, if lit { FACE_OVER } else { FACE });
    p.circle_stroke(middle, size, Stroke::new(1_f32, RIM));
    p.line_segment(
        [on(*value, size * 0.3), on(*value, size - 1.)],
        Stroke::new(2_f32, C::WHITE),
    );
    held
}
/// The slot, its scale and the cap. Marks sit where the cap's line meets them.
/// Returns whether the pointer holds it.
/// In trim mode it is yellow.
pub(super) fn fader(ui: &mut egui::Ui, area: Rect, gain: &mut f32, trims: bool) -> bool {
    let touch = ui.interact(area, ui.id().with("fader"), egui::Sense::click_and_drag());
    let level = f64::from(decibels(*gain).max(-144.));
    touch.widget_info(|| egui::WidgetInfo::slider(true, level, "Volume"));
    // One in the rack of a strip has a small cap and no marks.
    let small = area.height() < 100.;
    let thick = if small { 20. } else { 34. };
    let slot = Rect::from_center_size(area.center(), vec2(4., area.height() - thick));
    let y = |gain: f32| slot.bottom() - throw(gain) * slot.height();
    let held = ui.id().with("hold");
    if touch.double_clicked() || touch.clicked() && window::click_keys(&touch).alt {
        *gain = 1.;
    } else if touch.drag_started()
        && let Some(from) = ui.input(|i| i.pointer.press_origin())
    {
        // The cap keeps its distance to the pointer that took hold of it.
        ui.data_mut(|d| d.insert_temp(held, (from.y, y(*gain))));
    }
    if touch.dragged()
        && let Some(at) = touch.interact_pointer_pos()
        && let Some((from, cap)) = ui.data(|d| d.get_temp::<(f32, f32)>(held))
    {
        // Fine moves with Ctrl or Cmd, as elsewhere on a console.
        let slow = match ui.input(|i| i.modifiers.command) {
            true => 0.2,
            false => 1.,
        };
        let place = cap + (at.y - from) * slow;
        *gain = gain_at((slot.bottom() - place) / slot.height());
    }
    let lit = touch.hovered() || touch.dragged();
    let holds = touch.is_pointer_button_down_on();
    touch.on_hover_text("Double-click for 0 dB · Ctrl/Cmd-drag for fine moves");
    let p = ui.painter_at(area);
    for mark in [12i32, 6, 0, -5, -10, -15, -20, -30, -40, -60] {
        let at = y(10f32.powf(mark as f32 / 20.));
        if small {
            break;
        }
        let ink = if mark == 0 { C::WHITE } else { LABEL };
        for side in [-9., 5.] {
            let x = slot.center().x + side;
            p.hline(x..=x + 4., at, Stroke::new(1_f32, ink.gamma_multiply(0.6)));
        }
    }
    p.rect_filled(slot, 2., WELL);
    p.rect_stroke(
        slot,
        2.,
        Stroke::new(1_f32, EDGE),
        egui::StrokeKind::Outside,
    );
    let cap = Rect::from_center_size(
        pos2(slot.center().x, y(*gain)),
        vec2(20f32.min(area.width() - 2.), thick),
    );
    p.rect_filled(cap.translate(vec2(1., 2.)), 3., C::from_black_alpha(110));
    let shade = |v: u8| C::from_gray(if lit { v.saturating_add(18) } else { v });
    p.rect_filled(cap, 3., shade(118));
    let (upper, lower) = cap.split_top_bottom_at_fraction(0.5);
    p.rect_filled(upper.shrink2(vec2(1., 3.)), 1., shade(146));
    p.rect_filled(lower.shrink2(vec2(1., 3.)), 1., shade(96));
    p.rect_stroke(cap, 3., Stroke::new(1_f32, EDGE), egui::StrokeKind::Outside);
    let ink = if trims { YELLOW } else { C::WHITE };
    p.hline(cap.x_range(), cap.center().y, Stroke::new(2_f32, ink));
    if trims {
        p.rect_stroke(
            cap,
            3.,
            Stroke::new(1_f32, YELLOW),
            egui::StrokeKind::Inside,
        );
    }
    holds
}
/// If this was clicked to put out a light, whether with Alt for all of them.
fn cleared(touch: &egui::Response) -> Option<bool> {
    touch.clicked().then(|| window::click_keys(touch).alt)
}
/// Returns whether Alt was held if the clip light was clicked.
pub(super) fn show_meter(
    ui: &mut egui::Ui,
    area: Rect,
    bars: [f32; 2],
    clipped: [bool; 2],
) -> Option<bool> {
    let touch = ui.interact(area, ui.id().with("meter"), egui::Sense::click());
    let p = ui.painter_at(area);
    let scale = |level: f32| (1. + decibels(level) / FLOOR).clamp(0., 1.);
    let (top, bottom) = (area.top() + 9., area.bottom() - 2.);
    let y = |part: f32| bottom - part * (bottom - top);
    // A narrow strip has bars and no scale.
    let scaled = area.width() > 30.;
    // In a rack of sends it is narrower still.
    let slim = ((area.width() - 1.) / 2.).min(9.);
    let (first, step) = if scaled { (17., 11.) } else { (1., slim) };
    let gap = if slim < 9. { 1. } else { 2. };
    for mark in [0i32, 3, 6, 10, 15, 20, 30, 40, 50, 60] {
        if !scaled {
            break;
        }
        p.text(
            // The lowest one stands whole above the edge.
            pos2(
                area.left() + 14.,
                y(1. - mark as f32 / FLOOR).clamp(top + 3., bottom - 3.),
            ),
            Align2::RIGHT_CENTER,
            mark,
            FontId::proportional(8.),
            LABEL,
        );
    }
    for (side, level) in bars.into_iter().enumerate() {
        let left = area.left() + first + side as f32 * step;
        let column = left..=left + step - gap;
        let light = Rect::from_x_y_ranges(column.clone(), area.top()..=area.top() + 6.);
        p.rect_filled(light, 1., if clipped[side] { RED } else { WELL });
        p.rect_filled(
            Rect::from_x_y_ranges(column.clone(), top..=bottom),
            0.,
            WELL,
        );
        let mut from = 0.;
        // Green up to -12 dB, yellow up to -3 dB, then red.
        for (limit, color) in [
            (0.251, NUMBER),
            (0.708, C::from_rgb(232, 196, 60)),
            (1., RED),
        ] {
            let to = scale(level.min(limit));
            if to > from {
                let bar = Rect::from_x_y_ranges(column.clone(), y(to)..=y(from));
                p.rect_filled(bar, 0., color);
                from = to;
            }
        }
    }
    cleared(&touch.on_hover_text("Click to clear"))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use egui::Pos2;

    #[test]
    fn the_fader_reaches_every_level_and_reads_in_decibels() {
        for gain in [0., 0.001, 0.25, 1., 2., 4.] {
            let back = gain_at(throw(gain));
            assert!((back - gain).abs() <= gain * 1e-3, "{gain} became {back}");
        }
        assert!(throw(1.) > 0.55 && throw(1.) < 0.7);
        assert!((0..100).all(|n| gain_at(n as f32 / 100.) <= gain_at((n + 1) as f32 / 100.)));
        assert_eq!(gain_at(7.), LOUDEST);
        assert_eq!(
            [0., 1., 0.999_9, 2., 0.5].map(written),
            ["-∞", "0.0", "0.0", "+6.0", "-6.0"]
        );
        assert_eq!(understood("-inf"), Some(0.));
        assert_eq!(understood(" 0 dB"), Some(1.));
        assert_eq!(understood("40"), Some(LOUDEST));
        assert_eq!(understood("loud"), None);
        assert!((understood("-6,0").unwrap() - 0.501).abs() < 0.001);
    }
    #[test]
    fn a_hand_that_rests_on_a_pan_knob_is_told() {
        let track = Track {
            pan: Some(brotools_engine::Pan {
                left: 0.2,
                right: Some(0.4),
                center: 0.,
            }),
            ..Track::auxiliary("Strip".into())
        };
        for (x, side) in [(18., PanSide::Left), (55., PanSide::Right)] {
            let ctx = egui::Context::default();
            let at = pos2(x, 23.);
            let mut asked = vec![];
            for events in [
                vec![],
                vec![egui::Event::PointerMoved(at)],
                vec![],
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }],
                vec![],
            ] {
                let input = egui::RawInput {
                    events,
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    egui::Area::new("strip".into())
                        .fixed_pos(Pos2::ZERO)
                        .show(ctx, |ui| {
                            let area = Rect::from_min_size(Pos2::ZERO, vec2(76., 66.));
                            let ask = pans(ui, area, &track);
                            let own = riding::What::Pan(side);
                            asked.push(matches!(ask, Some(Ask::Touch(what)) if what == own));
                        });
                });
            }
            assert_eq!(asked.first(), Some(&false));
            assert_eq!(asked.last(), Some(&true), "at {x}");
            for y in [23., 55.] {
                let ctx = egui::Context::default();
                let pos = pos2(x, y);
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND | start::START,
                };
                let mut revealed = None;
                for events in [
                    vec![],
                    vec![egui::Event::PointerMoved(pos)],
                    vec![button(true), button(false)],
                ] {
                    let _ = ctx.run(
                        egui::RawInput {
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            egui::CentralPanel::default().frame(egui::Frame::NONE).show(
                                ctx,
                                |ui| {
                                    let area = Rect::from_min_size(Pos2::ZERO, vec2(76., 66.));
                                    match pans(ui, area, &track) {
                                        Some(Ask::View(what)) => revealed = what,
                                        Some(Ask::Mix(_)) => panic!("shortcut moved the pan"),
                                        _ => {}
                                    }
                                },
                            );
                        },
                    );
                }
                assert_eq!(revealed, Some(riding::What::Pan(side)), "{pos:?}");
            }
        }
    }
    #[test]
    fn meters_fall_and_the_clip_light_stays() {
        let mut meters = Meters::default();
        meters.listen(None, 1, &Default::default());
        meters.strips[0].level[1] = [1., 0.5];
        meters.strips[0].clipped = true;
        (0..200).for_each(|_| meters.listen(None, 1, &Default::default()));
        assert_eq!(meters.strips[0].level[1], [0.; 2]);
        assert!(meters.strips[0].clipped);
    }

    struct Window {
        ctx: egui::Context,
        studio: Studio,
        time: f64,
        _dir: tempfile::TempDir,
    }
    /// The pan of the first track moves from 37 to the right end.
    pub fn automate(studio: &mut Studio) -> Result<()> {
        let mut doc = studio.doc.clone().unwrap();
        let point = |frame, left| brotools_engine::PanPoint {
            frame,
            left,
            right: None,
            step: false,
        };
        doc.tracks[0].pan = Some(brotools_engine::Pan {
            left: 0.,
            right: None,
            center: -3.,
        });
        doc.tracks[0].pan_points = vec![point(0, 0.37), point(4_000, 1.)].into();
        studio.refresh(doc, studio.path.clone(), studio.pool.clone())
    }
    impl Window {
        fn new() -> Result<Self> {
            let dir = tempfile::tempdir()?;
            let file = dir.path().join("one.wav");
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut wav = hound::WavWriter::create(&file, spec)?;
            (0..4_800).try_for_each(|_| wav.write_sample(8_000i16))?;
            wav.finalize()?;
            let path = dir.path().join("mix.brotools");
            Session::stems(&path, &[file])?.save_new(&path)?;
            let mut studio = Studio::default();
            studio.run(Action::Open(path))?;
            let mut window = Self {
                ctx: egui::Context::default(),
                studio,
                time: 0.,
                _dir: dir,
            };
            window.frame(vec![]);
            window.frame(vec![]);
            Ok(window)
        }
        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900., 700.))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let studio = &mut self.studio;
            let _ = self.ctx.run(input, |ctx| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ctx, |ui| studio.mix_window(ui));
            });
        }
        fn drag(&mut self, from: Pos2, to: Pos2) {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.frame(vec![button(from, true)]);
            self.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(vec![button(to, false)]);
            self.frame(vec![]);
        }
    }
    #[test]
    fn dragging_a_fader_is_one_undo_step() -> Result<()> {
        let mut window = Window::new()?;
        // Whatever is between, the fader is the only thing that moves the gain.
        let x = 3. + 15.;
        let gain = |w: &Window| w.studio.doc.as_ref().unwrap().tracks[0].gain;
        let mut y = 690.;
        while gain(&window) == 1. && y > 200. {
            window.drag(pos2(x, y), pos2(x, y + 40.));
            y -= 10.;
        }
        assert!(gain(&window) < 0.8, "{}", gain(&window));
        window.studio.run(Action::Undo(false))?;
        assert_eq!(gain(&window), 1.);
        Ok(())
    }
    #[test]
    fn a_pan_can_be_turned_while_its_automation_is_off() -> Result<()> {
        let mut window = Window::new()?;
        automate(&mut window.studio)?;
        let pan = |w: &Window| groups::shown(w.studio.doc.as_ref().unwrap(), 0).pan;
        for off in [false, true] {
            if off {
                window
                    .studio
                    .set_automation(0, brotools_engine::AutomationMode::Off)?;
            }
            let before = pan(&window);
            let mut y = 690.;
            while pan(&window) == before && y > 100. {
                window.drag(pos2(48., y), pos2(78., y));
                y -= 10.;
            }
            assert_eq!(pan(&window) != before, off);
        }
        Ok(())
    }
    #[test]
    fn a_narrow_strip_keeps_a_working_fader() -> Result<()> {
        let mut window = Window::new()?;
        automate(&mut window.studio)?;
        let show = &mut window.studio.mixer_show;
        (show.narrow, show.inserts, show.sends, show.io) = (true, false, false, false);
        window.frame(vec![]);
        // Nothing but the color stands above the main section now.
        let slot = COLOR + 215. + 17.;
        let gain = |w: &Window| w.studio.doc.as_ref().unwrap().tracks[0].gain;
        let unity = slot + (1. - throw(1.)) * 212.;
        let before = window.studio.doc.clone();
        for (pos, what) in [
            (pos2(13., unity), riding::What::Volume),
            (pos2(35., COLOR + 201.), riding::What::Mute),
            (pos2(23., COLOR + 120.), riding::What::Pan(PanSide::Left)),
            (pos2(14., COLOR + 468.), riding::What::Volume),
        ] {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND | start::START,
            };
            window.frame(vec![egui::Event::PointerMoved(pos)]);
            window.frame(vec![button(true), button(false)]);
            assert_eq!(window.studio.auto_lanes.view(0), Some(what), "{pos:?}");
            assert_eq!(window.studio.doc, before);
        }
        window.studio.choose_track_view(0, None);
        window.drag(pos2(13., unity), pos2(13., unity + 60.));
        assert!(gain(&window) < 0.8, "{}", gain(&window));
        // With the faders away, the same place moves nothing.
        window.studio.mixer_show.faders = false;
        let before = gain(&window);
        window.drag(pos2(13., slot + 100.), pos2(13., slot + 30.));
        assert_eq!(gain(&window), before);
        Ok(())
    }
    #[test]
    fn a_held_fader_does_not_set_again_what_undo_took_back() -> Result<()> {
        let mut window = Window::new()?;
        let show = &mut window.studio.mixer_show;
        (show.narrow, show.inserts, show.sends, show.io) = (true, false, false, false);
        window.frame(vec![]);
        let from = pos2(13., COLOR + 215. + 17. + (1. - throw(1.)) * 212.);
        let gain = |w: &Window| w.studio.doc.as_ref().unwrap().tracks[0].gain;
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let to = |down| egui::Event::PointerMoved(from + vec2(0., down));
        window.frame(vec![to(0.)]);
        window.frame(vec![button(from, true)]);
        window.frame(vec![to(30.)]);
        window.frame(vec![to(60.)]);
        let moved = gain(&window);
        assert!(moved < 0.8, "{moved}");
        window.studio.run(Action::Undo(false))?;
        for down in [60., 70., 80.] {
            window.frame(vec![to(down)]);
            assert_eq!(gain(&window), 1.);
        }
        window.frame(vec![button(from + vec2(0., 80.), false)]);
        window.frame(vec![]);
        window.studio.run(Action::Undo(true))?;
        assert_eq!(gain(&window), moved);
        // The next drag moves it as ever.
        window.drag(from + vec2(0., 60.), from + vec2(0., 90.));
        assert!(gain(&window) < moved);
        Ok(())
    }
    #[test]
    fn closed_banks_stay_closed_until_they_are_first_filled() -> Result<()> {
        assert_eq!(Show::banks(true, false, 1), 0..1);
        assert_eq!(Show::banks(true, true, 1), 0..2);
        assert_eq!(Show::banks(false, true, 3), 1..3);
        assert!(Show::banks(false, false, 3).is_empty());
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        for _ in 0..5 {
            studio.rewire(Wire::Insert(0, "trim"))?;
        }
        assert!(!studio.mixer_show.more_inserts);
        studio.rewire(Wire::Insert(0, "trim"))?;
        assert!(studio.mixer_show.more_inserts && studio.show.more_inserts);
        studio.mixer_show.more_inserts = false;
        studio.rewire(Wire::Output(0, None))?;
        assert!(!studio.mixer_show.more_inserts);
        // What was just added is never out of sight.
        studio.view = View::Mix;
        studio.rewire(Wire::Insert(0, "trim"))?;
        assert!(studio.mixer_show.more_inserts);
        (studio.mixer_show.sends, studio.mixer_show.more_sends) = (false, true);
        studio.show.sends = false;
        studio.rewire(Wire::Bus(0))?;
        assert!(studio.mixer_show.sends && !studio.show.sends);
        Ok(())
    }
    #[test]
    fn the_shortcut_for_narrow_strips_mutes_no_clip() -> Result<()> {
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        studio.selection = Some((0, 0));
        let before = studio.doc.clone();
        let modifiers = egui::Modifiers {
            alt: true,
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            command: true,
            ..Default::default()
        };
        let key = egui::Event::Key {
            key: egui::Key::M,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        // Everything is let go of again before the second frame is drawn.
        for (held, narrow) in [(modifiers, true), (Default::default(), false)] {
            let input = egui::RawInput {
                modifiers: held,
                events: vec![key.clone()],
                ..Default::default()
            };
            let _ = window.ctx.run(input, |ctx| studio.shortcuts(ctx));
            assert_eq!(studio.mixer_show.narrow, narrow);
            assert_eq!(studio.doc, before);
        }
        Ok(())
    }
    #[test]
    fn showing_the_mixer_changes_nothing() -> Result<()> {
        let mut window = Window::new()?;
        window.studio.mixer_show.saturation = true;
        for gain in [4., 9.5, 0.77777] {
            window.studio.doc.as_mut().unwrap().tracks[0].gain = gain;
            window.studio.saved = window.studio.doc.clone();
            window.frame(vec![]);
            window.frame(vec![]);
            let now = window.studio.doc.as_ref().unwrap().tracks[0].gain;
            assert_eq!(now, gain);
            assert!(!window.studio.dirty());
        }
        Ok(())
    }
    #[test]
    fn another_session_starts_with_dark_meters() -> Result<()> {
        let mut window = Window::new()?;
        let path = window.studio.path.clone();
        window.studio.meters.listen(None, 1, &Default::default());
        window.studio.meters.strips[0].clipped = true;
        window.studio.run(Action::Open(path))?;
        assert!(window.studio.meters.strips.iter().all(|m| !m.clipped));
        Ok(())
    }
    #[test]
    fn wiring_changes_are_undone_in_one_step_and_loops_refused() -> Result<()> {
        let mut window = Window::new()?;
        let studio = &mut window.studio;
        let before = studio.doc.clone();
        studio.rewire(Wire::Bus(0))?;
        let tracks = &studio.doc.as_ref().unwrap().tracks;
        assert_eq!(tracks[0].routing.sends[0].bus, "Aux 1");
        assert!(tracks[1].routing.auxiliary);
        let master = brotools_engine::saturation::Master {
            enabled: true,
            drive: -50,
            ..Default::default()
        };
        let strip = brotools_engine::saturation::Channel {
            pre: true,
            bypass: true,
        };
        assert!(
            studio
                .command(edits::Command::StripSaturation(1, strip))
                .is_err()
        );
        studio.command(edits::Command::Saturation(master))?;
        studio.command(edits::Command::StripSaturation(0, strip))?;
        assert_eq!(
            studio.doc.as_ref().unwrap().tracks[0].props.saturation,
            strip
        );
        studio.run(Action::Undo(false))?;
        let doc = studio.doc.as_ref().unwrap();
        assert_eq!(doc.grouping.saturation, master);
        assert_eq!(doc.tracks[0].props.saturation, Default::default());
        studio.run(Action::Undo(false))?;
        assert_eq!(
            studio.doc.as_ref().unwrap().grouping.saturation,
            Default::default()
        );
        let send = BusSend {
            bus: "Aux 1".into(),
            gain: 0.5,
            pre_fader: true,
            ..Default::default()
        };
        studio.rewire(Wire::Change(0, 0, send.clone()))?;
        studio.rewire(Wire::Output(0, Some("Aux 1".into())))?;
        let kept = studio.doc.clone();
        // A bus cannot feed itself.
        assert!(
            studio
                .rewire(Wire::Output(1, Some("Aux 1".into())))
                .is_err()
        );
        assert_eq!(studio.doc, kept);
        assert_eq!(kept.unwrap().tracks[0].routing.sends, [send]);
        for _ in 0..3 {
            studio.run(Action::Undo(false))?;
        }
        assert_eq!(studio.doc, before);
        Ok(())
    }
}
