//! Turns stored mixer strips into engine tracks, auxiliaries and sends.
use super::{
    Clock, Position, Warnings,
    document::{Document, PluginRef},
    mixer::{BYPASS, Feed, Id, Kind, Lane, Mixer, PathRef, Slot, Strip},
    save::{Home, Homes, Origin, origin},
    settings, spend,
};
use brotools_engine::{
    Folder, GainPoint, MasterPath, MutePoint, Pan, PanPoint, Result, Send, Track,
    plugins::{self, Identity, Insert, Role, spec},
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Faders bottom out here and mean silence.
const SILENT: i32 = -1440;
/// Center level of the pan law. The session's own setting is not located yet.
pub(super) const CENTER: f32 = -3.;
/// Longest straight piece of a volume ramp, in tenths of a decibel.
const RAMP: i32 = 10;

/// The edits of one track, before its strip is applied.
pub(super) enum Source {
    /// One engine track per channel.
    Audio(Vec<Track>),
    Midi(Box<Track>),
}

/// How the channels of a path land on what hears it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fit {
    /// Left stays left and right stays right.
    Same,
    /// The path is one side of the bus.
    Side(usize),
    /// One channel, held on both sides of a mono strip.
    Mono,
}
impl Fit {
    /// The panner of a strip once this replaces it.
    fn pan(self, own: Option<Pan>, mono: bool) -> Option<Pan> {
        let both = |at, center| {
            Some(Pan {
                left: at,
                right: (!mono).then_some(at),
                center,
            })
        };
        match self {
            Self::Same => own,
            Self::Side(0) => both(-1., CENTER),
            Self::Side(_) => both(1., CENTER),
            Self::Mono => both(0., 0.),
        }
    }
    /// The same for a send whose strip pans differently. None would follow it.
    fn placed(self, own: Option<Pan>, mono: bool) -> Option<Pan> {
        self.pan(own, mono).or(if mono {
            Self::Mono.pan(None, true)
        } else {
            Some(Pan {
                left: -1.,
                right: Some(1.),
                center: CENTER,
            })
        })
    }
}

/// Where a path leads.
#[derive(Clone, Debug, PartialEq)]
struct Target {
    /// None is the stereo master.
    bus: Option<String>,
    fit: Fit,
}

struct Names(BTreeSet<String>);
impl Names {
    fn claim(&mut self, wanted: &str) -> String {
        let wanted = match wanted.trim() {
            "" => "Bus",
            name if name.eq_ignore_ascii_case("master") => "Master Fader",
            name => name,
        };
        let mut name = wanted.to_owned();
        let mut n = 2;
        while !self.0.insert(name.clone()) {
            name = format!("{wanted} {n}");
            n += 1;
        }
        name
    }
}

pub(super) fn level(tenths: i32) -> f32 {
    between(tenths, tenths, 0.)
}
/// The level part of the way along a ramp that is straight in decibels.
fn between(from: i32, to: i32, part: f64) -> f32 {
    let tenths = f64::from(from) + (f64::from(to) - f64::from(from)) * part;
    if tenths <= f64::from(SILENT) {
        0.
    } else {
        10f64.powf(tenths / 200.).min(4.) as f32
    }
}
pub(super) fn frame(at: Position, clock: &Clock) -> Result<u64> {
    // Automation can start ahead of the session. Only its value matters there.
    match at {
        Position::Ticks(n) if clock.exact(n) < 0. => Ok(0),
        at => clock.frame(at),
    }
}

/// Volume breakpoints as an absolute gain curve.
fn curve(volumes: &Lane, clock: &Clock, budget: &mut usize) -> Result<Vec<GainPoint>> {
    let mut line = Vec::<(u64, f32)>::new();
    let mut from = 0;
    // Where the ramp into the last point began.
    let mut origin = (0, 0);
    for &(at, v) in &volumes.points {
        let at = frame(at, clock)?;
        let Some(&(before, _)) = line.last() else {
            line.push((at, level(v)));
            (from, origin) = (v, (at, v));
            continue;
        };
        if at < before {
            return Err("volume automation runs backwards".into());
        }
        if at == before {
            // A jump. Keep the old value up to the sample ahead of it.
            line.pop();
            if at > 0 && line.last().is_none_or(|p| p.0 < at - 1) {
                let part = match at - origin.0 {
                    0 => 1.,
                    span => (at - 1 - origin.0) as f64 / span as f64,
                };
                line.push((at - 1, between(origin.1, from, part)));
            }
            line.push((at, level(v)));
            (from, origin) = (v, (at, v));
            continue;
        }
        // Ramps are straight in decibels and the engine's are straight in level.
        let span = at - before;
        let pieces = u64::from(v.abs_diff(from).div_ceil(RAMP.unsigned_abs())).min(span);
        spend(budget, usize::try_from(pieces.max(1))?)?;
        for n in 1..pieces {
            let place = before + (u128::from(span) * u128::from(n) / u128::from(pieces)) as u64;
            // Measured from the rounded place, which matters on short ramps.
            let part = (place - before) as f64 / span as f64;
            line.push((place, between(from, v, part)));
        }
        line.push((at, level(v)));
        (origin, from) = ((before, from), v);
    }
    let point = |(frame, gain)| GainPoint {
        frame,
        gain,
        step: false,
    };
    Ok(line.into_iter().map(point).collect())
}

/// Volume of a strip or send as a fixed gain or a curve.
fn gains(feed: &Feed, clock: &Clock, budget: &mut usize) -> Result<(f32, Vec<GainPoint>)> {
    if !feed.volumes.moves() {
        return Ok((level(feed.volume), vec![]));
    }
    Ok((1., curve(&feed.volumes, clock, budget)?))
}
/// The button and the moves of a mute. The button only counts for live inputs then.
/// Says with a warning if points run backwards, which this program never writes.
fn mutes(
    feed: &Feed,
    clock: &Clock,
    name: &str,
    warnings: &mut Warnings,
    budget: &mut usize,
) -> Result<(bool, Arc<[MutePoint]>)> {
    if !feed.mutes.moves() {
        return Ok((feed.mute, Arc::default()));
    }
    let (mut out, backwards) = switches(&feed.mutes, clock, budget)?;
    if backwards {
        warnings.push(json!({"track":name,"mute_automation_runs_backwards":true}));
    }
    // All of the moves can lie ahead of the session.
    // One that differs from the button stays, as live inputs follow the button.
    if matches!(out[..], [one] if one.mute == feed.mute) {
        out.clear();
    }
    Ok((feed.mute, out.into()))
}
/// A lane that is on or off, and whether its points run backwards.
fn switches(lane: &Lane, clock: &Clock, budget: &mut usize) -> Result<(Vec<MutePoint>, bool)> {
    let mut out = Vec::<MutePoint>::new();
    spend(budget, lane.points.len())?;
    let (mut before, mut backwards) = (None, false);
    for &(at, v) in &lane.points {
        let (frame, mute) = (frame(at, clock)?, v != 0);
        // Places that differ can be the same frame, so they are compared as stored.
        backwards |= match (before.replace(at), at) {
            (Some(Position::Ticks(a)), Position::Ticks(b)) => a > b,
            (Some(Position::Samples(a)), Position::Samples(b)) => a > b,
            (Some(a), _) => self::frame(a, clock)? > frame,
            (None, _) => false,
        };
        // The last one of several at one place counts.
        while out.last().is_some_and(|p| p.frame >= frame) {
            out.pop();
        }
        if out.last().is_none_or(|p| p.mute != mute) {
            out.push(MutePoint { frame, mute });
        }
    }
    // The first value counts ahead of the first point, also if that is a jump.
    let first = lane.points[0].1 != 0;
    if !backwards && out.first().is_some_and(|p| p.frame > 0 && p.mute != first) {
        let anchor = MutePoint {
            frame: 0,
            mute: first,
        };
        out.insert(0, anchor);
    }
    Ok((out, backwards))
}
/// The moves of the bypass of a plug-in, if one of ours stands in for it and they say
/// nothing else than on and off.
fn bypasses(
    lane: &Lane,
    to: &Insert,
    clock: &Clock,
    budget: &mut usize,
) -> Result<Option<Arc<[GainPoint]>>> {
    let known = spec(&to.plugin).is_some_and(|s| s.role != Role::Notes);
    if !known || lane.odd || lane.points.iter().any(|p| !matches!(p.1, 0 | 1)) {
        return Ok(None);
    }
    let (all, backwards) = switches(lane, clock, budget)?;
    let points = all.iter().map(|p| GainPoint {
        frame: p.frame,
        gain: f32::from(u8::from(p.mute)),
        step: true,
    });
    Ok((!backwards).then(|| points.collect::<Vec<_>>().into()))
}
/// The moves of a control of a plug-in, in the range that ours has for it. They are
/// straight in the original, and both have the same kind of scale. None if anything of
/// them has no place in ours.
fn turns(
    lane: &Lane,
    scale: &settings::Scale,
    clock: &Clock,
    budget: &mut usize,
) -> Result<Option<Arc<[GainPoint]>>> {
    if lane.odd || !lane.long {
        return Ok(None);
    }
    spend(budget, 2 * lane.points.len())?;
    let mut out = Vec::<(u64, f64)>::new();
    for &(at, v) in &lane.points {
        let (at, Some(spot)) = (frame(at, clock)?, scale.spot(v)) else {
            return Ok(None);
        };
        if let Some(&(before, held)) = out.last() {
            if at < before {
                return Ok(None);
            }
            if at == before {
                // A jump. Keep the old place up to the sample ahead of it.
                out.pop();
                let from = out.last().copied();
                if at > 0 && from.is_none_or(|p| p.0 < at - 1) {
                    let place = from.map_or(held, |(a, x)| {
                        x + (held - x) * ((at - 1 - a) as f64 / (at - a) as f64)
                    });
                    out.push((at - 1, place));
                }
            }
        }
        out.push((at, spot));
    }
    let point = |(frame, spot)| GainPoint {
        frame,
        gain: spot as f32,
        step: false,
    };
    Ok(Some(out.into_iter().map(point).collect()))
}
/// Position of a panner in the engine's range.
fn spot(at: i32) -> f32 {
    at.clamp(-100, 100) as f32 / 100.
}
/// Moves of both sides, joined at every point of either.
fn pans(feed: &Feed, clock: &Clock, budget: &mut usize) -> Result<Vec<PanPoint>> {
    let Some(left) = feed
        .left
        .filter(|_| feed.lefts.moves() || feed.rights.moves())
    else {
        return Ok(vec![]);
    };
    // A side that rests keeps its stored position.
    let mut line = |lane: &Lane, rest: i32| -> Result<Vec<(u64, f32)>> {
        if !lane.moves() {
            return Ok(vec![(0, spot(rest))]);
        }
        spend(budget, 2 * lane.points.len())?;
        let mut out = Vec::<(u64, f32)>::new();
        for &(at, v) in &lane.points {
            let at = frame(at, clock)?;
            if let Some(&(before, held)) = out.last() {
                if at < before {
                    return Err("pan automation runs backwards".into());
                }
                if at == before {
                    // A jump. Keep the old place up to the sample ahead of it.
                    out.pop();
                    let from = out.last().copied();
                    if at > 0 && from.is_none_or(|p| p.0 < at - 1) {
                        // Still on the ramp that led here.
                        let place = from.map_or(held, |(a, x)| {
                            let part = (at - 1 - a) as f64 / (at - a) as f64;
                            x + (held - x) * part as f32
                        });
                        out.push((at - 1, place));
                    }
                }
            }
            out.push((at, spot(v)));
        }
        Ok(out)
    };
    let left = line(&feed.lefts, left)?;
    let right = feed.right.map(|r| line(&feed.rights, r)).transpose()?;
    let value = |line: &[(u64, f32)], at: u64| {
        let after = line.partition_point(|p| p.0 <= at);
        match (after.checked_sub(1).map(|n| line[n]), line.get(after)) {
            (Some((a, x)), Some(&(b, y))) => {
                (x + (y - x) * ((at - a) as f64 / (b - a) as f64) as f32).clamp(-1., 1.)
            }
            (Some((_, x)), None) => x,
            (None, Some(&(_, y))) => y,
            (None, None) => 0.,
        }
    };
    let sides = left.iter().chain(right.iter().flatten());
    let frames = sides.map(|p| p.0).collect::<BTreeSet<_>>();
    let point = |frame| PanPoint {
        frame,
        left: value(&left, frame),
        right: right.as_ref().map(|r| value(r, frame)),
        step: false,
    };
    Ok(frames.into_iter().map(point).collect())
}

fn pan(feed: &Feed) -> Option<Pan> {
    Some(Pan {
        left: spot(feed.left?),
        right: feed.right.map(spot),
        center: CENTER,
    })
}

fn identity(row: &PluginRef) -> Identity {
    Identity {
        name: row.name.clone(),
        manufacturer: row.manufacturer.clone(),
        product: row.product.clone(),
        variant: row.variant.clone(),
        bundle: row.bundle.clone(),
    }
}
/// Its counterpart listens to a key input.
fn keyed(row: &PluginRef) -> bool {
    spec(&Insert::standing_in(identity(row)).plugin).is_some_and(|s| s.keyed)
}

struct Desk<'a> {
    /// Controls of plug-ins that move: the strip, the slot there, which one, and how.
    turning: Vec<(usize, usize, &'a str, &'a Lane)>,
    /// How many controls of plug-ins move on each strip and are not applied.
    moving: BTreeMap<usize, u64>,
    mixer: &'a Mixer,
    plugins: &'a [PluginRef],
    /// Bus name of each auxiliary with an input, in mixer order.
    readers: Vec<(Id, String)>,
    /// Bus name of each master fader by the path it controls.
    masters: Vec<(Id, String)>,
    /// One tap per key path, ahead of anything else that listens to it.
    keys: Vec<(Id, String)>,
    /// Buses that carry sends straight to an output.
    direct: Vec<(Id, String)>,
    /// Strips that hand one channel of a wider path to a mono listener.
    picks: BTreeMap<(String, usize), String>,
    /// Strips that pass one side on in place.
    sides: BTreeMap<(Option<String>, usize), String>,
    picking: Vec<Track>,
    names: Names,
    /// Muted bus for strips that lead nowhere.
    sink: Option<String>,
    outputs: BTreeSet<String>,
    /// Plug-ins without a counterpart, and unread controls of the others.
    missing: BTreeMap<String, u64>,
    unread: BTreeMap<String, (u64, BTreeSet<String>)>,
}
impl<'a> Desk<'a> {
    fn channels(&self, id: &Id) -> &[u16] {
        self.mixer.paths.get(id).map_or(&[], |p| &p.channels)
    }
    fn meet(&self, a: &Id, b: &Id) -> bool {
        let other = self.channels(b);
        a == b || self.channels(a).iter().any(|c| other.contains(c))
    }
    /// Sub-paths carry channels of the output they belong to.
    fn hardware(&self, id: &Id) -> bool {
        let mut real = self.mixer.paths.iter().filter(|(_, p)| p.hardware);
        real.any(|(other, _)| self.meet(id, other))
    }
    /// Everything that hears this path. Master faders come ahead of the rest,
    /// and each side of a wider path can have one of its own.
    fn follow(&mut self, path: &PathRef, past_master: bool) -> Vec<Target> {
        let mine = self.channels(&path.id).to_vec();
        let owner = |channel: Option<&u16>| {
            let mut masters = self.masters.iter().filter(|_| !past_master);
            masters
                .position(|(bus, _)| {
                    *bus == path.id || channel.is_some_and(|c| self.channels(bus).contains(c))
                })
                .map(|n| self.masters[n].clone())
        };
        match mine[..] {
            [left, right, ..] => {
                let owners = [owner(Some(&left)), owner(Some(&right))];
                if owners[0] == owners[1] {
                    let [whole, _] = owners;
                    return self.reach(path, &mine, whole, None);
                }
                let sides = owners.into_iter().enumerate();
                let sides = sides.map(|(side, own)| self.reach(path, &mine, own, Some(side)));
                sides.collect::<Vec<_>>().concat()
            }
            _ => {
                let owner = owner(mine.first());
                self.reach(path, &mine, owner, None)
            }
        }
    }
    /// The listeners of a path, or of only one side of it.
    fn reach(
        &mut self,
        path: &PathRef,
        mine: &[u16],
        master: Option<(Id, String)>,
        only: Option<usize>,
    ) -> Vec<Target> {
        let covered = master.is_some();
        let mut heard = Vec::from_iter(master);
        if !covered {
            let all = self.readers.iter().chain(&self.keys);
            heard.extend(all.filter(|r| self.meet(&r.0, &path.id)).cloned());
        }
        let mut out = Vec::new();
        for (bus, name) in heard {
            let theirs = self.channels(&bus);
            let (name, fit) = match (mine, theirs) {
                ([one], [left, _, ..]) if one == left => (name, Fit::Side(0)),
                ([one], [_, right, ..]) if one == right => (name, Fit::Side(1)),
                ([_], _) => (name, Fit::Mono),
                ([_, _, ..], [one]) => {
                    let at = mine.iter().position(|c| c == one).unwrap_or(0) % 2;
                    if only.is_some_and(|side| side != at) {
                        continue;
                    }
                    (self.pick(name, at), Fit::Same)
                }
                _ => match only {
                    Some(side) => (self.isolate(Some(name), side), Fit::Same),
                    None => (name, Fit::Same),
                },
            };
            out.push(Target {
                bus: Some(name),
                fit,
            });
        }
        if !covered && self.hardware(&path.id) {
            self.outputs.insert(path.name.clone());
            // A mono output has no place in the stereo master of its own.
            let mono = mine.len() == 1;
            out.push(Target {
                bus: only.map(|side| self.isolate(None, side)),
                fit: if mono { Fit::Mono } else { Fit::Same },
            });
        }
        out
    }
    /// A bus that silences the other side on the way to `to`.
    fn isolate(&mut self, to: Option<String>, side: usize) -> String {
        if let Some(name) = self.sides.get(&(to.clone(), side)) {
            return name.clone();
        }
        let label = ["left", "right"][side];
        let goal = to.as_deref().unwrap_or("Output");
        let mut bus = Track::auxiliary(self.names.claim(&format!("{goal} {label} only")));
        bus.balance = [-1., 1.][side];
        bus.routing.output = to.clone();
        let name = bus.name.clone();
        self.picking.push(bus);
        self.sides.insert((to, side), name.clone());
        name
    }
    /// A bus that passes one of its two channels on to both sides of `to`.
    fn pick(&mut self, to: String, side: usize) -> String {
        if let Some(name) = self.picks.get(&(to.clone(), side)) {
            return name.clone();
        }
        let label = ["left", "right"][side];
        let mut bus = Track::auxiliary(self.names.claim(&format!("{to} {label} in")));
        let mut name = bus.name.clone();
        bus.pan = Fit::Mono.pan(None, side == 0);
        bus.routing.output = Some(to.clone());
        self.picking.push(bus);
        if side == 1 {
            // A panner without a right side reads the left, so silence that first.
            name = self.isolate(Some(name), side);
        }
        self.picks.insert((to, side), name.clone());
        name
    }
    fn all(&mut self, paths: &[PathRef], past_master: bool) -> Vec<Target> {
        let mut out = Vec::new();
        for path in paths {
            for target in self.follow(path, past_master) {
                if !out.contains(&target) {
                    out.push(target);
                }
            }
        }
        out
    }
    fn sink(&mut self) -> String {
        if self.sink.is_none() {
            self.sink = Some(self.names.claim("No output"));
        }
        self.sink.clone().unwrap_or_default()
    }

    fn rack(
        &mut self,
        (place, strip): (usize, &'a Strip),
        warnings: &mut Warnings,
    ) -> Result<Vec<Insert>> {
        let mut out = Vec::new();
        let (mut moving, mut inactive) = (0u64, 0u64);
        for slot in &strip.inserts {
            let row = self
                .plugins
                .get(slot.plugin)
                .ok_or("insert references an unknown plug-in")?;
            let mut insert = Insert::standing_in(identity(row));
            self.settings(slot, &row.name, &mut insert);
            insert.bypass = !slot.active || slot.control(BYPASS).is_some_and(|v| v != 0);
            inactive += u64::from(!slot.active);
            let lanes = slot.controls.iter().filter(|l| l.1.moves());
            for (id, lane) in lanes {
                moving += 1;
                if slot.active {
                    self.turning.push((place, out.len(), id, lane));
                }
            }
            out.push(insert);
        }
        if inactive > 0 {
            warnings.push(json!({"track":strip.name,"inactive_inserts":inactive}));
        }
        if moving > 0 {
            self.moving.insert(place, moving);
        }
        Ok(out)
    }
    /// The moves of plug-ins, once all else has its room. One that cannot be used costs
    /// only itself.
    fn turn(&mut self, homes: &Homes, tracks: &mut [Track], clock: &Clock, budget: &mut usize) {
        for (place, n, id, lane) in std::mem::take(&mut self.turning) {
            let home = homes.iter().find(|h| h.strip == place).map(|h| h.origin);
            let own = [home, Some(origin(Origin::Rack, place))];
            let mut tracks = tracks.iter_mut().filter(|t| own.contains(&t.origin));
            let mut left = *budget;
            let Some(insert) = tracks.find_map(|t| t.inserts.get_mut(n)) else {
                continue;
            };
            let (own, read) = if id == BYPASS {
                (plugins::BYPASS, bypasses(lane, insert, clock, &mut left))
            } else {
                let Some(scale) = settings::scale(insert, |s| s.id == id) else {
                    continue;
                };
                (scale.to, turns(lane, &scale, clock, &mut left))
            };
            if let Ok(Some(points)) = read
                && let Some(moving) = self.moving.get_mut(&place)
            {
                insert.moves.insert(own.into(), points);
                *moving -= 1;
                *budget = left;
            }
        }
    }
    fn settings(&mut self, slot: &Slot, name: &str, insert: &mut Insert) {
        insert.original_state = Some(slot.state.iter().map(|b| format!("{b:02x}")).collect());
        let Some(known) = spec(&insert.plugin) else {
            *self.missing.entry(name.into()).or_default() += 1;
            return;
        };
        let unread = settings::apply(slot, insert);
        if !unread.is_empty() {
            let (count, controls) = self.unread.entry(name.into()).or_default();
            *count += 1;
            controls.extend(unread);
        }
        if known.keyed
            && let Some(path) = &slot.key
        {
            let mut taps = self.keys.iter();
            insert.key = taps.find(|k| k.0 == path.id).map(|k| k.1.clone());
        }
    }

    /// Sends need a bus. Give one that reaches an output a bus of its own.
    fn direct(&mut self, path: &PathRef) -> String {
        if let Some((_, name)) = self.direct.iter().find(|d| d.0 == path.id) {
            return name.clone();
        }
        let name = self.names.claim(&path.name);
        self.direct.push((path.id, name.clone()));
        name
    }

    /// Fader, pan, outputs and sends. Inserts are left to the caller.
    /// Says whether the track pans the way its strip did.
    fn fill(
        &mut self,
        track: &mut Track,
        strip: &Strip,
        clock: &Clock,
        warnings: &mut Warnings,
        budget: &mut usize,
    ) -> Result<bool> {
        let main = strip.main.as_ref().ok_or("strip has no main output")?;
        track.balance = 0.;
        track.pan = pan(main);
        track.props.inactive = !strip.active;
        (track.mute, track.mute_points) = mutes(main, clock, &strip.name, warnings, budget)?;
        let (gain, drawn) = gains(main, clock, budget)?;
        track.gain = gain;
        track.gain_points = drawn.into();
        let paths: Arc<[PanPoint]> = pans(main, clock, budget)?.into();
        // Only the output of a strip can be the master itself.
        let mut targets = self.all(&main.to, strip.kind == Kind::Master);
        targets.sort_by_key(|t| (t.bus.is_some(), t.fit != Fit::Same));
        let own = track.pan;
        // Whether the track itself pans the way the strip did.
        let mut carried = true;
        if targets.is_empty() {
            track.pan_points = paths.clone();
            track.routing.output = Some(self.sink());
        } else {
            let first = targets.remove(0);
            track.pan = first.fit.pan(own, strip.mono);
            carried = first.fit == Fit::Same;
            if carried {
                track.pan_points = paths.clone();
            }
            track.routing.output = first.bus;
        }
        for target in targets {
            let Some(bus) = target.bus else { continue };
            let pan = (!carried || target.fit != Fit::Same)
                .then(|| target.fit.placed(own, strip.mono))
                .flatten();
            let along = pan.is_some() && target.fit == Fit::Same;
            track.routing.sends.push(Send {
                bus,
                gain: 1.,
                pan,
                pan_points: if along {
                    paths.clone()
                } else {
                    Default::default()
                },
                ..Default::default()
            });
        }
        let mut silent = Vec::new();
        for feed in &strip.sends {
            let (place, drift) = if feed.follows {
                (own, paths.clone())
            } else {
                (pan(feed), pans(feed, clock, budget)?.into())
            };
            let (gain, drawn) = gains(feed, clock, budget)?;
            let drawn: Arc<[GainPoint]> = drawn.into();
            let (mute, mute_points) = mutes(feed, clock, &strip.name, warnings, budget)?;
            let mut reached = false;
            for path in &feed.to {
                for target in self.follow(path, false) {
                    reached = true;
                    let bus = match target.bus {
                        Some(bus) => bus,
                        None => self.direct(path),
                    };
                    let along = feed.follows && feed.post && carried && target.fit == Fit::Same;
                    let own_path = !along && target.fit == Fit::Same;
                    track.routing.sends.push(Send {
                        suspended: Default::default(),
                        trim_points: Default::default(),
                        surround: None,
                        mute_points: mute_points.clone(),
                        mark: Default::default(),
                        bus,
                        gain,
                        mute,
                        gain_points: drawn.clone(),
                        pan_points: if own_path {
                            drift.clone()
                        } else {
                            Default::default()
                        },
                        pre_fader: !feed.post,
                        pan: if along {
                            None
                        } else {
                            target.fit.placed(place, strip.mono)
                        },
                        still: None,
                        safe: false,
                    });
                }
            }
            if !reached {
                silent.extend(feed.to.iter().map(|p| p.name.clone()));
            }
        }
        if !silent.is_empty() {
            warnings.push(json!({"track":strip.name,"sends_without_listener":silent}));
        }
        Ok(carried)
    }
}
impl Desk<'_> {
    /// Strips that are Master Faders here too, and their paths. Ours have one path at most
    /// and two channels, and there is one place where all outputs meet. So a real one has
    /// to be alone ahead of outputs that all have its two channels. That is how those of
    /// real sessions have it, or they have no path. All others become Aux Inputs.
    fn leads(&self) -> BTreeMap<usize, MasterPath> {
        let strips = &self.mixer.strips;
        let of = |s: &'_ Strip| {
            let sends = s.sends.iter().flat_map(|f| &f.to);
            let all = s.main.iter().flat_map(|m| &m.to).chain(sends);
            all.map(|p| p.id).collect::<Vec<_>>()
        };
        let plain = |s: &Strip| {
            let moved = |m: &Feed| {
                m.mute || m.mutes.moves() || m.mutes.odd || m.left.is_some() || m.right.is_some()
            };
            let main = s.main.as_ref().is_some_and(|m| !moved(m));
            s.kind == Kind::Master && s.active && !s.mono && main && s.sends.is_empty()
        };
        let alone = |place: usize, id: &Id| {
            let own = self.channels(id);
            let whole = own.len() == 2 && own[0] != own[1] && self.hardware(id);
            // What plays there, or into another output.
            let fits =
                |to: &Id| self.channels(to) == own || !self.hardware(to) && !self.meet(to, id);
            let mut others = strips.iter().enumerate().filter(|s| s.0 != place);
            whole
                && others.all(|(_, s)| {
                    let to = of(s);
                    let hears = s.input.is_some_and(|input| self.meet(&input, id));
                    let leads = s.kind == Kind::Master && to.iter().any(|t| self.meet(t, id));
                    to.iter().all(fits) && !hears && !leads
                })
        };
        let lead = |(place, strip): (usize, &Strip)| {
            let path = match of(strip)[..] {
                [] => MasterPath::Nothing,
                [id] if alone(place, &id) => MasterPath::Main,
                _ => return None,
            };
            Some((place, path))
        };
        if self.mixer.unled {
            return BTreeMap::new();
        }
        let masters = strips.iter().enumerate().filter(|s| plain(s.1));
        masters.filter_map(lead).collect()
    }
}
/// The mixer rows have to list the same tracks as the edits, in the same order.
pub(super) fn matches(mixer: &Mixer, doc: &Document) -> bool {
    let named = |kind: Kind| {
        let strips = mixer.strips.iter().filter(move |s| s.kind == kind);
        strips.map(|s| s.name.as_str())
    };
    let audio = named(Kind::Audio).count();
    let midi = named(Kind::Instrument).count();
    audio <= doc.tracks.len()
        && midi <= doc.midi_playlists.len()
        && named(Kind::Audio).eq(doc.tracks[..audio].iter().map(|t| t.name.as_str()))
        && named(Kind::Instrument).eq(doc.midi_playlists[..midi].iter().map(|p| p.name.as_str()))
}

/// Builds the session's tracks in mixer order. `taken` lists names in use elsewhere.
pub(super) fn build(
    mixer: &Mixer,
    plugins: &[PluginRef],
    sources: &[Source],
    taken: BTreeSet<String>,
    clock: &Clock,
    warnings: &mut Warnings,
    budget: &mut usize,
) -> Result<(Vec<Track>, Homes)> {
    let mut names = Names(taken);
    for source in sources {
        let tracks = match source {
            Source::Audio(lanes) => lanes.as_slice(),
            Source::Midi(track) => std::slice::from_ref(&**track),
        };
        names.0.extend(tracks.iter().map(|t| t.name.clone()));
    }
    let mut desk = Desk {
        mixer,
        plugins,
        readers: vec![],
        masters: vec![],
        keys: vec![],
        direct: vec![],
        picks: BTreeMap::new(),
        sides: BTreeMap::new(),
        picking: vec![],
        names,
        sink: None,
        outputs: BTreeSet::new(),
        missing: BTreeMap::new(),
        unread: BTreeMap::new(),
        turning: vec![],
        moving: BTreeMap::new(),
    };
    for strip in &mixer.strips {
        if let Some(why) = strip.look.unread {
            warnings.push(json!({"track":strip.name,"comments_unread":why}));
        }
    }
    if !mixer.unfolded.is_empty() {
        warnings.push(json!({"folders_unread":mixer.unfolded}));
    }
    // All that were seen have the same bytes, so none tells where this would be.
    let basic = mixer.strips.iter().filter(|s| s.kind == Kind::Folder);
    let basic = basic.map(|s| &s.name).collect::<Vec<_>>();
    if !basic.is_empty() {
        warnings.push(json!({"folders_partly_read":basic}));
    }
    // Buses need their names before anything can point at them.
    let mut sources = sources.iter();
    let mut rows = Vec::new();
    let leads = desk.leads();
    let folder = |n: usize| mixer.folders.iter().any(|f| f.0 == n);
    let number = |n: usize| mixer.numbers[&mixer.strips[n].id];
    for (place, strip) in mixer.strips.iter().enumerate() {
        let source = match strip.kind {
            Kind::Folder if folder(place) => None,
            Kind::Folder | Kind::Vca => continue,
            Kind::Audio | Kind::Instrument => {
                Some(sources.next().ok_or("mixer lists an unknown track")?)
            }
            Kind::Auxiliary | Kind::Master => None,
        };
        let bus = match source {
            Some(Source::Midi(_)) => None,
            Some(Source::Audio(lanes)) if lanes.len() == 1 => None,
            _ => Some(desk.names.claim(&strip.name)),
        };
        if let (Some(name), true) = (&bus, strip.active) {
            if strip.kind == Kind::Auxiliary
                && let Some(input) = strip.input
            {
                desk.readers.push((input, name.clone()));
            }
            if strip.kind == Kind::Master && !leads.contains_key(&place) {
                let paths = strip.main.iter().flat_map(|m| &m.to);
                desk.masters.extend(paths.map(|p| (p.id, name.clone())));
            }
        }
        rows.push((place, strip, source, bus));
    }
    for slot in mixer.strips.iter().flat_map(|s| &s.inserts) {
        // Listeners add their own inserts, so a detector never shares one.
        if let Some(path) = &slot.key
            && plugins.get(slot.plugin).is_some_and(keyed)
            && !desk.keys.iter().any(|k| k.0 == path.id)
        {
            let name = desk.names.claim(&format!("{} key", path.name));
            desk.keys.push((path.id, name));
        }
    }

    let mut out = Vec::new();
    let mut homes = Homes::new();
    for (place, strip, source, bus) in rows {
        let mut track = match source {
            Some(Source::Midi(track)) => (**track).clone(),
            Some(Source::Audio(lanes)) if lanes.len() == 1 => lanes[0].clone(),
            _ => {
                let name = bus.clone().unwrap_or_default();
                match leads.get(&place) {
                    Some(path) => {
                        let mut track = Track::master_fader(&name, false, None);
                        if let Some(master) = &mut track.routing.master {
                            master.path.clone_from(path);
                        }
                        track
                    }
                    None => Track::auxiliary(name),
                }
            }
        };
        if folder(place) {
            let (id, closed) = (number(place), false);
            track.props.folder = Some(Folder { id, closed });
        }
        let around = mixer.folders.iter().find(|f| f.1.contains(&place));
        let within = around.map(|f| number(f.0));
        track.props.within = within;
        // A basic folder has no levels that are known.
        let basic = strip.kind == Kind::Folder;
        track.routing.auxiliary &= !basic;
        let inserts = match basic {
            true => vec![],
            false => desk.rack((place, strip), warnings)?,
        };
        let pans = match &strip.main {
            _ if basic => false,
            Some(main) if leads.contains_key(&place) => {
                let (gain, drawn) = gains(main, clock, budget)?;
                (track.gain, track.gain_points) = (gain, drawn.into());
                false
            }
            _ => desk.fill(&mut track, strip, clock, warnings, budget)?,
        };
        track.props.comments.clone_from(&strip.look.comments);
        track.props.comments_unread = strip.look.unread.is_some();
        track.props.file_color = strip.look.color;
        let own = track.origin.get_or_insert(origin(Origin::Strip, place));
        homes.push(Home {
            strip: place,
            origin: *own,
            pans,
        });
        let drawn = !track.gain_points.is_empty() || !track.mute_points.is_empty();
        let moved = track.gain != 1. || track.mute || drawn;
        let master = strip.kind == Kind::Master && !track.is_master();
        if master && !inserts.is_empty() && moved {
            // Master fader inserts sit behind the fader, ours ahead of it.
            let mut rack = Track::auxiliary(desk.names.claim(&format!("{} inserts", track.name)));
            rack.origin = Some(origin(Origin::Rack, place));
            rack.inserts = inserts;
            rack.routing.output = track.routing.output.replace(rack.name.clone());
            rack.routing.sends = std::mem::take(&mut track.routing.sends);
            out.extend([track, rack]);
            continue;
        }
        track.inserts = inserts;
        out.push(track);
        if let (Some(bus), Some(Source::Audio(lanes))) = (bus, source) {
            out.extend(lanes.iter().cloned().map(|mut lane| {
                lane.routing.output = Some(bus.clone());
                lane.props.within = within;
                lane
            }));
        }
    }
    for (_, name) in std::mem::take(&mut desk.keys) {
        let mut bus = Track::auxiliary(name);
        bus.routing.output = Some(desk.sink());
        out.push(bus);
    }
    for (_, name) in std::mem::take(&mut desk.direct) {
        out.push(Track::auxiliary(name));
    }
    out.append(&mut desk.picking);
    for i in untangle(&mut out, warnings) {
        // Silence is safer than sending a loop to the speakers. Moves can open the
        // mute, and without an output it would play into the master.
        out[i].mute = true;
        out[i].routing.output = Some(desk.sink());
    }
    if let Some(name) = desk.sink.take() {
        let mut sink = Track::auxiliary(name);
        sink.mute = true;
        out.push(sink);
    }
    desk.turn(&homes, &mut out, clock, budget);
    for (place, moving) in desk.moving.iter().filter(|m| *m.1 > 0) {
        let name = &mixer.strips[*place].name;
        warnings.push(json!({"track":name,"plugin_automation":moving}));
    }
    desk.report(warnings);
    Ok((out, homes))
}

/// The engine runs strips in order, so a loop through buses has to open
/// somewhere. Only connections that are part of a loop are candidates. Returns the
/// tracks that lost their output.
fn untangle(tracks: &mut [Track], warnings: &mut Warnings) -> Vec<usize> {
    let mut cut = Vec::new();
    let index = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.name.clone(), i))
        .collect::<BTreeMap<_, _>>();
    loop {
        let group = loops(tracks, &index);
        let looped = |i: usize, bus: &String| {
            index
                .get(bus)
                .is_some_and(|&to| to == i || group[to] == group[i])
        };
        let mut found = None;
        for (i, track) in tracks.iter().enumerate() {
            let sends = &track.routing.sends;
            if let Some(n) = sends.iter().position(|s| looped(i, &s.bus)) {
                found = Some((i, 0, n));
                break;
            }
            // Without a send to drop, a key goes first and an output last.
            let mut keys = track.inserts.iter();
            let key = keys.position(|p| p.key.as_ref().is_some_and(|k| looped(i, k)));
            let output = track.routing.output.as_ref().filter(|b| looped(i, b));
            let next = key.map(|n| (i, 1, n)).or(output.map(|_| (i, 2, 0)));
            if next.is_some_and(|n| found.is_none_or(|f: (usize, u8, usize)| n.1 < f.1)) {
                found = next;
            }
        }
        let Some((i, kind, n)) = found else {
            return cut;
        };
        let track = &mut tracks[i];
        warnings.push(match kind {
            0 => json!({"track":track.name,"feedback_send":track.routing.sends.remove(n).bus}),
            1 => json!({"track":track.name,"feedback_key":track.inserts[n].key.take()}),
            _ => {
                cut.push(i);
                json!({"track":track.name,"feedback_output":track.routing.output.take()})
            }
        });
    }
}

/// Strips that can reach each other share a number.
fn loops(tracks: &[Track], index: &BTreeMap<String, usize>) -> Vec<usize> {
    let mut ahead = vec![Vec::new(); tracks.len()];
    let mut back = vec![Vec::new(); tracks.len()];
    for (i, track) in tracks.iter().enumerate() {
        let route = &track.routing;
        let buses = route
            .output
            .iter()
            .chain(route.sends.iter().map(|s| &s.bus));
        let fed = buses.map(|b| (i, index.get(b)));
        let keys = track.inserts.iter().filter_map(|p| p.key.as_ref());
        for (from, to) in fed.filter_map(|(i, b)| Some((i, *b?))) {
            ahead[from].push(to);
            back[to].push(from);
        }
        for &from in keys.filter_map(|k| index.get(k)) {
            ahead[from].push(i);
            back[i].push(from);
        }
    }
    let mut order = Vec::with_capacity(tracks.len());
    let mut seen = vec![false; tracks.len()];
    for first in 0..tracks.len() {
        if std::mem::replace(&mut seen[first], true) {
            continue;
        }
        let mut path = vec![(first, 0)];
        while let Some((at, next)) = path.last_mut() {
            if let Some(&to) = ahead[*at].get(*next) {
                *next += 1;
                if !std::mem::replace(&mut seen[to], true) {
                    path.push((to, 0));
                }
            } else {
                order.push(*at);
                path.pop();
            }
        }
    }
    let mut group = vec![usize::MAX; tracks.len()];
    for &first in order.iter().rev() {
        let mut reach = vec![first];
        while let Some(at) = reach.pop() {
            if group[at] == usize::MAX {
                group[at] = first;
                reach.extend(&back[at]);
            }
        }
    }
    group
}

impl Desk<'_> {
    fn report(&self, warnings: &mut Warnings) {
        for (name, count) in &self.missing {
            warnings.push(json!({"plugin_without_counterpart":name,"inserts":count}));
        }
        for (name, (count, controls)) in &self.unread {
            warnings.push(json!({"plugin_controls":name,"inserts":count,"controls":controls}));
        }
        let wide = |p: &super::mixer::Path| p.hardware && p.channels.len() > 2;
        if self.outputs.len() > 1 || self.mixer.paths.values().any(wide) {
            warnings.push(json!({"outputs_in_stereo":self.outputs}));
        }
        let strips = |test: &dyn Fn(&Strip) -> bool| {
            let found = self.mixer.strips.iter().filter(|s| test(s));
            found.map(|s| s.name.clone()).collect::<Vec<_>>()
        };
        let inactive = strips(&|s| !s.active);
        if !inactive.is_empty() {
            warnings.push(json!({"inactive_tracks":inactive}));
        }
        // Extra outputs of an instrument plug-in are not paths of the mixer.
        let foreign = strips(&|s| {
            s.input
                .is_some_and(|id| !self.mixer.paths.contains_key(&id))
        });
        if !foreign.is_empty() {
            warnings.push(json!({"inputs_from_plugins":foreign}));
        }
        let vcas = strips(&|s| s.kind == Kind::Vca);
        let moving = |s: &Strip| s.main.as_ref().is_some_and(|m| m.volumes.moves());
        if !vcas.is_empty() && self.mixer.strips.iter().any(moving) {
            warnings.push(json!({"vca_automation":vcas}));
        }
    }
}
