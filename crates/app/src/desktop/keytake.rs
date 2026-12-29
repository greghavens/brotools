//! What keyboards play while a take runs, and how it gets into the tracks.
use super::*;
use brotools_engine::{
    midi::Score,
    midi_heard::{Ears, Pass, Played, passes},
    midi_take::{Merge, Overdub, Written},
};
use brotools_surface::keys::Message;
use skin::*;
use std::collections::BTreeMap;
use toolbar::BLUE;

#[derive(Default)]
pub(super) struct KeyTake {
    ears: Ears,
    /// MIDI Merge. Without it a take replaces what is there.
    pub merge: bool,
    pub release: Merge,
}
/// What came of a take.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Told {
    pub written: Written,
    /// Tracks that got nothing, and why.
    pub lost: Vec<String>,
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
        self.ears.hear(all);
    }
    /// A take begins, or the wait for the first note of one.
    pub fn begin(&mut self) {
        self.ears.begin();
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
    /// take was when something was played. `first` ended a wait: what came from
    /// then on, but before playback was heard, begins with the take.
    pub fn write(
        &mut self,
        doc: &mut Session,
        lanes: &BTreeMap<usize, Vec<Pass>>,
        how: Overdub,
        first: Option<Instant>,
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
        let place = |at| match first.is_some_and(|first| at >= first) {
            true => clock(at).max(0),
            false => clock(at),
        };
        let bar = Score::compile(doc)?.frame_at_tick(0)?;
        for (&i, lane) in lanes {
            let Some(track) = doc.tracks.get(i) else {
                continue;
            };
            let (name, from) = (track.name.clone(), track.props.listen.clone());
            let mut next = doc.clone();
            let done = passes(&take, &from, lane, bar, |at| Some(place(at)))
                .and_then(|rounds| next.record_midi(i, &rounds, how));
            match done {
                Ok(new) => {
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
                if ui.radio(self.release == how, name).clicked() {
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
