//! The Nudge value, and what moves or trims by it.
use super::*;
use brotools_engine::{Clips, timecode::Timecode};
use edits::Command;
use egui::{Key, Modifiers};
use rulers::{Bars, Units};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Feel {
    #[default]
    Straight,
    Dotted,
    Triplet,
}
/// How far a nudge goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Value {
    Bars(u32),
    /// A part of a whole note.
    Note(u32, Feel),
    Millis(u32),
    /// Hundredths of a frame of timecode.
    Frames(u32),
    Film(u32),
    Samples(u32),
}
impl Value {
    /// The symbol next to its name.
    pub fn art(self) -> Option<&'static str> {
        let Self::Note(part, feel) = self else {
            return None;
        };
        icons::note_beside(part, feel == Feel::Dotted, feel == Feel::Triplet)
    }
    pub fn name(self) -> String {
        match self {
            Self::Bars(1) => "1 bar".into(),
            Self::Bars(n) => format!("{n} bars"),
            Self::Note(n, Feel::Straight) => format!("1/{n} note"),
            Self::Note(n, Feel::Dotted) => format!("1/{n} dotted"),
            Self::Note(n, Feel::Triplet) => format!("1/{n} triplet"),
            Self::Millis(1000) => "1 second".into(),
            Self::Millis(n) => format!("{n} ms"),
            Self::Film(1) => "1 film frame".into(),
            Self::Film(16) => "1 foot".into(),
            Self::Film(n) if n % 16 == 0 => format!("{} feet", n / 16),
            Self::Film(n) => format!("{n} film frames"),
            Self::Frames(1) => "1 sub frame".into(),
            Self::Frames(25) => "1/4 frame".into(),
            Self::Frames(100) => "1 frame".into(),
            Self::Frames(n) if n % 100 == 0 => format!("{} frames", n / 100),
            Self::Frames(n) => format!("{n} sub frames"),
            Self::Samples(1) => "1 sample".into(),
            Self::Samples(n) => format!("{n} samples"),
        }
    }
    /// Where a place goes, or nothing ahead of the session. What it is off a
    /// line of the scale it stays off.
    pub fn from(self, at: u64, later: bool, bars: &Bars) -> Option<u64> {
        u64::try_from(self.reach(at, later, bars)?).ok()
    }
    /// The same, and ahead of the session it goes on as its first bar is.
    pub fn reach(self, at: u64, later: bool, bars: &Bars) -> Option<i128> {
        let now = i128::from(at);
        let move_by = |by: u64| {
            let by = i128::from(by);
            Some(if later { now + by } else { now - by })
        };
        let rate = u64::from(bars.rate().max(1));
        match self {
            Self::Samples(n) => move_by(n.into()),
            Self::Millis(n) => move_by((u64::from(n) * rate + 500) / 1000),
            Self::Film(n) => {
                let by = i64::from(n);
                let hz = bars.rate().max(1);
                bars.film
                    .step(at, if later { by } else { -by }, hz)
                    .map(i128::from)
                    .or_else(|| move_by(bars.film.rate.sample_of(u64::from(n), hz)))
            }
            Self::Frames(n) => {
                let (code, hz) = (bars.code, bars.rate().max(1));
                if n % 100 == 0 {
                    let by = i64::from(n / 100);
                    let to = code.reach(at, if later { by } else { -by }, hz);
                    // No frame is ahead of midnight, but their length is known.
                    return to.or_else(|| move_by(code.rate.sample_of(u64::from(n / 100), hz)));
                }
                // The length of a second of frames is exact enough for parts.
                let many = u64::from(code.rate.count());
                let long = code.rate.sample_of(many * 1000, hz);
                move_by((u64::from(n) * long + many * 50_000) / (many * 100_000))
            }
            Self::Bars(n) => {
                let away = bars.bars_away(at, n, later);
                bars.reach(at, away, later)
            }
            Self::Note(part, feel) => {
                let (times, parts) = match feel {
                    Feel::Straight => (1, 1),
                    Feel::Dotted => (3, 2),
                    Feel::Triplet => (2, 3),
                };
                let ticks = 4 * bars.ppq() * times;
                bars.reach(at, (ticks, part * parts), later)
            }
        }
    }
    /// The one above it in the menu of its scale. The topmost stays.
    pub fn larger(self, code: Timecode) -> Self {
        let all = values(self.units(), code, self.feel());
        let bigger = |v: &&Self| v.size() > self.size();
        all.iter().rev().find(bigger).copied().unwrap_or(self)
    }
    fn smaller(self, code: Timecode) -> Self {
        let all = values(self.units(), code, self.feel());
        let less = |v: &&Self| v.size() < self.size();
        all.iter().find(less).copied().unwrap_or(self)
    }
    /// Only for comparing values of one scale and one feel.
    fn size(self) -> u32 {
        match self {
            Self::Bars(n) => n * 1000,
            Self::Note(n, _) => 1000 / n,
            Self::Millis(n) | Self::Frames(n) | Self::Film(n) | Self::Samples(n) => n,
        }
    }
    fn feel(self) -> Feel {
        match self {
            Self::Note(_, feel) => feel,
            _ => Feel::Straight,
        }
    }
    fn units(self) -> Units {
        match self {
            Self::Bars(_) | Self::Note(..) => Units::Bars,
            Self::Millis(_) => Units::Minutes,
            Self::Frames(_) => Units::Timecode,
            Self::Film(_) => Units::Feet,
            Self::Samples(_) => Units::Samples,
        }
    }
}
/// The values in the menu of a scale, from the largest.
fn values(units: Units, code: Timecode, feel: Feel) -> Vec<Value> {
    match units {
        Units::Bars => {
            let bars = [8, 4, 2, 1].map(Value::Bars);
            let notes = [2, 4, 8, 16, 32, 64].map(|n| Value::Note(n, feel));
            bars.into_iter().chain(notes).collect()
        }
        Units::Minutes => [1000, 500, 100, 10, 1].map(Value::Millis).into(),
        Units::Feet => [32, 16, 8, 4, 2, 1].map(Value::Film).into(),
        Units::Timecode => {
            let many = if code.rate.count().is_multiple_of(25) {
                5
            } else {
                6
            };
            let count = code.rate.count() * 100;
            [count, many * 100, 100, 25, 1].map(Value::Frames).into()
        }
        Units::Samples => [10_000, 1000, 100, 10, 2, 1].map(Value::Samples).into(),
    }
}

/// The value of each scale, and which scale counts.
pub(super) struct Nudge {
    /// The scale of its own, when it does not follow the main one.
    pub own: Option<Units>,
    values: [Value; Units::ALL.len()],
}
impl Default for Nudge {
    fn default() -> Self {
        Self {
            own: None,
            values: [
                Value::Note(4, Feel::Straight),
                Value::Millis(10),
                Value::Frames(100),
                Value::Film(16),
                Value::Samples(100),
            ],
        }
    }
}
impl Nudge {
    fn slot(units: Units) -> usize {
        Units::ALL.iter().position(|u| u.0 == units).unwrap_or(0)
    }
    pub fn value(&self, main: Units) -> Value {
        self.values[Self::slot(self.own.unwrap_or(main))]
    }
    pub fn set(&mut self, value: Value) {
        self.values[Self::slot(value.units())] = value;
    }
}

/// Clips and what they were.
pub(super) type Held = Vec<((usize, usize), brotools_engine::Clip)>;

/// What a key nudges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum What {
    /// The selection and the clips that are wholly in it.
    Clips,
    /// The selection alone.
    Range,
    /// One end of the selection.
    Start,
    End,
    /// What the clips play. They stay where they are.
    Inside,
    /// One end of the clips.
    TrimStart,
    TrimEnd,
}

impl Studio {
    pub(super) fn nudge_value(&self) -> Value {
        self.nudge.value(self.units)
    }
    /// Plus and Minus, with what is held with them.
    pub(super) fn nudge_keys(&mut self, ctx: &egui::Context) -> bool {
        let (all, alt, shift) = (Modifiers::COMMAND, Modifiers::ALT, Modifiers::SHIFT);
        let keys = [
            (Modifiers::NONE, Some(What::Clips)),
            (shift, Some(What::Range)),
            (alt | shift, Some(What::Start)),
            (all | shift, Some(What::End)),
            (alt, Some(What::TrimStart)),
            (all, Some(What::TrimEnd)),
            (start::START, Some(What::Inside)),
            // The value itself.
            (all | alt, None),
        ];
        let grid = alt | start::START;
        let find = |e: &egui::Event| {
            let egui::Event::Key {
                key: key @ (Key::Plus | Key::Minus),
                physical_key,
                pressed: true,
                modifiers,
                ..
            } = e
            else {
                return None;
            };
            // Only the keypad has a Plus of its own.
            let typed = *key == Key::Plus && physical_key.is_some_and(|k| k != Key::Plus);
            let hit = keys.iter().find(|k| start::exact(*modifiers, k.0));
            // With Start those beside the letters do something else.
            let other = start::is_held(*modifiers) && *physical_key == Some(Key::Minus);
            hit.filter(|_| !typed && !other)
                .map(|k| (k.1, *key == Key::Plus))
        };
        let of_grid = |e: &egui::Event| match e {
            egui::Event::Key {
                key: key @ (Key::Plus | Key::Minus),
                physical_key,
                pressed: true,
                modifiers,
                ..
            } if start::exact(*modifiers, grid) && *physical_key != Some(Key::Minus) => {
                Some(*key == Key::Plus)
            }
            _ => None,
        };
        let steps = ctx.input_mut(|i| {
            let all = i.events.iter().filter_map(of_grid).collect::<Vec<_>>();
            i.events.retain(|e| of_grid(e).is_none());
            all
        });
        steps.iter().for_each(|larger| self.step_grid(*larger));
        let struck = ctx.input_mut(|i| {
            let all = i.events.iter().filter_map(find).collect::<Vec<_>>();
            i.events.retain(|e| find(e).is_none());
            all
        });
        for &(what, later) in &struck {
            match what {
                Some(what) => self.nudge_selection(what, later, self.nudge_value()),
                None => {
                    let code = self.doc.as_ref().map(|d| d.timecode).unwrap_or_default();
                    let now = self.nudge_value();
                    self.nudge.set(match later {
                        true => now.larger(code),
                        false => now.smaller(code),
                    });
                }
            }
        }
        !struck.is_empty() || !steps.is_empty()
    }
    pub(super) fn nudge_selection(&mut self, what: What, later: bool, by: Value) {
        if self.doc.is_none() {
            return;
        }
        if what == What::Clips {
            // What was selected in a lane is its points.
            match self.nudge_points(later, by) {
                Ok(false) => {}
                Ok(true) => return,
                Err(e) => {
                    self.status = format!("Error · {e}");
                    return;
                }
            }
        }
        let command = match what {
            What::Clips => {
                let clips = self.area().is_ok_and(|a| !a.clips.is_empty());
                clips.then_some(Command::Nudge(by, later))
            }
            What::Inside => Some(Command::Slip(by, later)),
            What::TrimStart | What::TrimEnd => {
                let start = what == What::TrimStart;
                Some(Command::NudgeEnd(self.trimmed(), start, by, later))
            }
            _ => None,
        };
        let Some(command) = command else {
            if let Err(e) = self.nudge_range(what, later, by) {
                self.status = format!("Error · {e}");
            }
            return;
        };
        self.action(command.into());
    }
    /// These clips as they are.
    pub(super) fn held(&self, clips: Clips) -> Option<Held> {
        let doc = self.doc.as_ref()?;
        let own = |(t, c): (usize, usize)| Some(((t, c), doc.tracks.get(t)?.clips.get(c)?.clone()));
        clips.into_iter().map(own).collect()
    }
    /// The clips of the last trim, while they and the selection are as it left
    /// them. The longer range could take in others by now.
    fn trimmed(&self) -> Option<Clips> {
        let (span, clips) = self.editing.trims.as_ref()?;
        let doc = self.doc.as_ref()?;
        let same = |((t, c), was): &((usize, usize), brotools_engine::Clip)| {
            doc.tracks.get(*t).and_then(|t| t.clips.get(*c)) == Some(was)
        };
        let still = self.span.as_ref() == Some(span) && clips.iter().all(same);
        still.then(|| clips.iter().map(|c| c.0).collect())
    }
    /// Move the selection or one end of it, or the insertion point.
    pub(super) fn nudge_range(&mut self, what: What, later: bool, by: Value) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let bars = Bars::new(doc, &self.score);
        let off = "the nudge leaves the session";
        let go = |at| by.from(at, later, &bars).ok_or(off);
        let point = self.paste_target.unwrap_or(0);
        let (range, tracks) = match (&self.span, self.area()) {
            // Its very ends, also behind the end of the session.
            (Some(span), _) => (span.range(), span.tracks()),
            (None, Ok(area)) => (area.range.clone(), area.span().tracks()),
            (None, Err(_)) => (self.edited(), point..=point),
        };
        let to = match what {
            What::Start => go(range.start)?..range.end,
            What::End => range.start..go(range.end)?,
            _ => {
                let start = go(range.start)?;
                let length = range.end - range.start;
                start..start.checked_add(length).ok_or(off)?
            }
        };
        if to.start > to.end {
            return Err("the selection ends there".into());
        }
        let lane = self.span.as_ref().and_then(tools::Span::lane);
        self.mark(tools::Span::over(tracks, &to).in_lane(lane))?;
        self.picked();
        Ok(())
    }
    /// How far a nudge moves something that starts here.
    pub(super) fn nudge_by(&self, doc: &Session, at: u64, by: Value, later: bool) -> Result<i64> {
        let to = by.from(at, later, &Bars::new(doc, &self.score));
        let to = i128::from(to.ok_or("the nudge leaves the session")?);
        Ok(i64::try_from(to - i128::from(at))?)
    }
    /// Trim one end of each clip by the value.
    pub(super) fn nudge_ends(
        &self,
        doc: &mut Session,
        pool: &MediaPool,
        clips: &Clips,
        (start, by, later): (bool, Value, bool),
    ) -> Result<()> {
        let rate = doc.sample_rate;
        let (zone, edge): (_, fn(&brotools_engine::Clip) -> u64) = match start {
            true => (tools::Zone::TrimStart, |c| c.start),
            false => (tools::Zone::TrimEnd, |c| c.start + c.frames),
        };
        let mut made = Vec::new();
        for &(t, c) in clips {
            let sides = clip_members(doc, t, c)?;
            if doc.tracks[t].frozen.is_some() {
                let name = &doc.tracks[t].name;
                return Err(format!("{name} is frozen. Unfreeze it to edit it.").into());
            }
            // Both sides of a pair change together, with the first.
            if sides.iter().any(|&n| n < t && clips.contains(&(n, c))) {
                continue;
            }
            let from = edge(&doc.tracks[t].clips[c]);
            let to = from.checked_add_signed(self.nudge_by(doc, from, by, later)?);
            let drag = |to| {
                let one = |&n: &usize| {
                    let old = &doc.tracks[n].clips[c];
                    let media = pool.length(&self.path, rate, old);
                    let media = media.unwrap_or(old.offset + old.frames);
                    tools::drag_edge(old, zone, to, Some(media))
                };
                sides.iter().map(one).collect::<Result<Vec<_>>>()
            };
            // As far as both recordings reach.
            let to = to.unwrap_or(0);
            let ends = drag(to)?;
            let least = ends.iter().map(edge).min_by_key(|e| e.abs_diff(from));
            let new = drag(least.unwrap_or(to))?;
            made.extend(sides.iter().map(|&n| (n, c)).zip(new));
        }
        for ((t, c), new) in made {
            let old = &mut doc.tracks[t].clips[c];
            edits::may_change(old, &new, self.allowed())?;
            *old = new;
        }
        Ok(())
    }
    /// The Nudge value menu, by scale.
    pub(super) fn nudge_menu(&mut self, ui: &mut egui::Ui) {
        let code = self.doc.as_ref().map(|d| d.timecode).unwrap_or_default();
        let now = self.nudge_value();
        let mut pick = None;
        for value in values(now.units(), code, now.feel()) {
            if ui.selectable_label(now == value, value.name()).clicked() {
                pick = Some(value);
                ui.close();
            }
        }
        if let Value::Note(part, feel) = now {
            ui.separator();
            for (own, name) in [(Feel::Dotted, "Dotted"), (Feel::Triplet, "Triplet")] {
                if ui.selectable_label(feel == own, name).clicked() {
                    let to = if feel == own { Feel::Straight } else { own };
                    pick = Some(Value::Note(part, to));
                }
            }
        }
        // A value of the user's own.
        let custom = match now {
            Value::Millis(n) => Some((n, 600_000, " ms")),
            Value::Film(n) => Some((n, 360_000, " film frames")),
            Value::Frames(n) => Some((n, 360_000, " sub frames")),
            Value::Samples(n) => Some((n, 100_000_000, " samples")),
            _ => None,
        };
        if let Some((mut n, most, unit)) = custom {
            let edit = egui::DragValue::new(&mut n).range(1..=most).suffix(unit);
            if ui.add(edit).changed() {
                pick = Some(match now {
                    Value::Millis(_) => Value::Millis(n),
                    Value::Frames(_) => Value::Frames(n),
                    Value::Film(_) => Value::Film(n),
                    _ => Value::Samples(n),
                });
            }
        }
        if let Some(value) = pick {
            self.nudge.set(value);
        }
        ui.separator();
        let mut follows = self.nudge.own.is_none();
        for (units, name) in Units::ALL {
            let on = now.units() == units;
            if ui.selectable_label(on, name).clicked() {
                // Another scale than the main one is one of its own.
                self.nudge.own = Some(units);
            }
        }
        if ui
            .checkbox(&mut follows, "Follow Main Time Scale")
            .changed()
        {
            self.nudge.own = (!follows).then(|| now.units());
        }
    }
}

#[cfg(test)]
#[path = "nudge_tests.rs"]
mod tests;
