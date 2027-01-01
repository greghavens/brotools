//! What keyboards play while a take runs, and how it gets into the tracks.
use super::*;
use brotools_engine::{
    Quantize,
    midi::Score,
    midi_heard::{Ears, Pass, Played, each_pass},
    midi_take::{Merge, Overdub, Round, Struck, Written},
};
use brotools_surface::keys::Message;
use skin::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use toolbar::BLUE;

#[derive(Default)]
pub(super) struct KeyTake {
    ears: Ears,
    pub filter: input_filter::Filter,
    recording_filter: input_filter::Filter,
    wait_from: Option<Instant>,
    excluded_trigger: Option<Instant>,
    /// MIDI Merge. Without it a take replaces what is there.
    pub merge: bool,
    pub release: Merge,
}
/// How a take is written.
pub(super) struct Way {
    /// From which frame of the take on, in order. The button can be pressed
    /// while it runs.
    pub over: Vec<(i64, Overdub)>,
    /// How long controllers count wherever it merges, as chosen last.
    pub release: Merge,
    /// A pass in which nothing was played leaves the ones before it alone.
    pub heard_only: bool,
    /// From when on something could end a wait, and the tracks that have
    /// recorded since. What came with that or later, but before playback was
    /// heard, begins with the take there.
    pub first: Option<(Instant, BTreeSet<usize>)>,
    /// Input Quantize with its seed, or why it cannot work.
    pub quantize: Option<Result<(Quantize, u64)>>,
}
impl Way {
    /// The parts of a pass where it replaces what is there.
    fn gone(&self, pass: &Pass) -> Vec<Range<u64>> {
        let long = pass.range.end - pass.range.start;
        let end = pass.from.saturating_add_unsigned(long);
        let next = self.over.iter().skip(1).map(|x| x.0).chain([i64::MAX]);
        let mut all = Vec::<Range<u64>>::new();
        for (&(from, how), to) in self.over.iter().zip(next) {
            let (from, to) = (from.max(pass.from), to.min(end));
            if how != Overdub::Replace || from >= to {
                continue;
            }
            let [from, to] = [from, to].map(|at| pass.range.start + at.abs_diff(pass.from));
            match all.last_mut() {
                Some(last) if last.end == from => last.end = to,
                _ => all.push(from..to),
            }
        }
        all
    }
}
/// What came of a take.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Told {
    pub written: Written,
    /// How many tracks got something that was played.
    pub tracks: usize,
    /// Tracks that got nothing, and why.
    pub lost: Vec<String>,
    /// Tracks where notes stay as they were played, and why.
    pub unmoved: Vec<String>,
    /// Too much was played, and the end of it is missing.
    pub full: bool,
}
impl KeyTake {
    /// Everything that is played, also while no take runs, as a key can be
    /// down before one begins.
    pub fn hear(&mut self, played: &[Message]) {
        let all = played.iter().map(|m| {
            let mut bytes = [0; 3];
            bytes[..m.bytes().len()].copy_from_slice(m.bytes());
            Played {
                port: m.port.clone(),
                at: m.at,
                bytes,
            }
        });
        self.ears.hear_if(all, |p| {
            let keep = self.recording_filter.accepts(p.bytes);
            if !keep && self.wait_from.is_some_and(|from| p.at >= from) && wait::begins(&p.bytes) {
                self.excluded_trigger =
                    Some(self.excluded_trigger.map_or(p.at, |old| old.min(p.at)));
            }
            keep
        });
    }
    /// A take begins, or the wait for the first note of one.
    pub fn begin(&mut self) {
        self.recording_filter = self.filter;
        self.wait_from = None;
        self.excluded_trigger = None;
        self.ears
            .begin_if(|p| self.recording_filter.accepts(p.bytes));
    }
    pub fn wait_from(&mut self, from: Instant) {
        self.wait_from = Some(from);
        self.excluded_trigger = None;
    }
    #[cfg(test)]
    pub fn kept(&mut self) -> usize {
        self.ears.finish().map_or_else(|x| x.len(), |x| x.len())
    }
    /// Nothing of the take is wanted.
    pub fn give_up(&mut self) {
        let _ = self.ears.finish();
    }
    /// How a take is written now. Loop Record leaves no choice.
    pub fn how(&self, looped: bool) -> Overdub {
        match self.merge && !looped {
            true => Overdub::Merge(self.release),
            false => Overdub::Replace,
        }
    }
    /// The take is over. Each track gets the passes that it recorded, and one
    /// that cannot take them leaves the others alone. `clock` tells where the
    /// take was when something was played.
    pub fn write(
        &mut self,
        doc: &mut Session,
        lanes: BTreeMap<usize, impl Iterator<Item = Pass>>,
        way: &Way,
        clock: impl Fn(Instant) -> i64,
    ) -> Result<Told> {
        let (take, full) = match self.ears.finish() {
            Ok(take) => (take, false),
            Err(take) => (take, true),
        };
        let mut told = Told {
            full,
            ..Default::default()
        };
        // Only now is everything here, in the order it was played.
        let first = way.first.as_ref().and_then(|(from, _)| {
            let mut could = take.iter().filter(|p| p.at >= *from);
            let accepted = could.find(|p| wait::begins(&p.bytes)).map(|p| p.at);
            let excluded = self.excluded_trigger.filter(|at| at >= from);
            accepted.into_iter().chain(excluded).min()
        });
        let bar = Score::compile(doc)?.frame_at_tick(0)?;
        let how = Overdub::Merge(way.release);
        for (i, lane) in lanes {
            let Some(track) = doc.tracks.get(i) else {
                continue;
            };
            let early = way.first.as_ref().is_some_and(|(_, all)| all.contains(&i));
            let first = first.filter(|_| early);
            let place = |at| match first.is_some_and(|first| at >= first) {
                true => clock(at).max(0),
                false => clock(at),
            };
            let (name, from) = (track.name.clone(), track.props.listen.clone());
            let mut next = doc.clone();
            let mut rounds = Vec::<Round>::new();
            let quiet = |r: &Round| r.played.is_empty() && r.left_out == 0;
            let struck = |s: &Struck| s.bytes[0] >> 4 == 9 && s.bytes[2] > 0;
            let give = |pass: &Pass, mut round: Round| {
                if way.heard_only && !round.played.iter().any(struck) {
                    return;
                }
                round.gone = way.gone(pass);
                // One more of these changes nothing.
                let same = rounds.last().is_some_and(|last| {
                    quiet(last) && last.range == round.range && last.gone == round.gone
                });
                if !(same && quiet(&round)) {
                    rounds.push(round);
                }
            };
            let done = each_pass(&take, &from, lane, bar, |at| Some(place(at)), give);
            let done = done.and_then(|()| match &way.quantize {
                Some(Ok((to, seed))) => next.record_quantized(i, &rounds, how, to, *seed),
                other => {
                    let new = next.record_midi(i, &rounds, how)?;
                    let why = other.as_ref().and_then(|q| q.as_ref().err());
                    Ok((new, why.filter(|_| new.notes > 0).map(|e| e.to_string())))
                }
            });
            match done {
                Ok((new, why)) => {
                    told.tracks += usize::from(new.any);
                    told.unmoved.extend(why.map(|why| format!("{name}: {why}")));
                    *doc = next;
                    told.written.notes += new.notes;
                    told.written.left_out += new.left_out;
                }
                Err(e) => told.lost.push(format!("{name}: {e}")),
            }
        }
        Ok(told)
    }
    /// The button in the transport.
    pub fn merge_button(&mut self, ui: &mut egui::Ui, place: Rect, looped: bool) {
        let name = "MIDI Merge";
        let on = self.merge && !looped;
        let face = Key::new(name, name).lit(on, BLUE).enabled(!looped);
        let press = key(ui, place, face);
        let ink = if on { C::WHITE } else { LABEL };
        let ink = if looped { ink.gamma_multiply(0.4) } else { ink };
        icons::mark(ui, place, "midi-merge", ink);
        if press.clicked() {
            self.merge ^= true;
        }
        if looped {
            return;
        }
        press.context_menu(|ui| {
            for (name, how) in [
                ("Latch", Merge::Latch),
                ("Latch Until Next Event", Merge::UntilNext),
            ] {
                if skin::radio(ui, self.release == how, name).clicked() {
                    self.release = how;
                    ui.close();
                }
            }
        });
    }
}

#[cfg(test)]
#[path = "keytake_tests.rs"]
mod tests;
