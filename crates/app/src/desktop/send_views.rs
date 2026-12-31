//! Sends in the racks of the main window: their meters, and the views that show
//! the controls of one send on every track.
use super::*;
use mix::SendMeter;

/// Slots stand in groups of five, A-E and F-J.
const BANK: usize = 5;
/// The menu names that many.
const NAMED: usize = 10;
/// From one slot to the next, and with controls below it.
const ROW: f32 = 18.;
const OPEN: f32 = 92.;
/// The controls begin here below the top of their slot, and are this high.
const BELOW: f32 = 20.;
const HIGH: f32 = 71.;

/// How much higher a rack is with the controls of these slots.
pub(in crate::desktop) fn extra(sends: &Sends, slots: Range<usize>) -> f32 {
    sends.expanded.range(slots).count() as f32 * (OPEN - ROW)
}
/// The sends of one track, as both windows show them.
pub(in crate::desktop) struct Rack<'a> {
    pub track: usize,
    pub paths: &'a paths::Names,
    pub sends: &'a Sends,
    pub levels: &'a [SendMeter],
    /// Show Send Assignment Level Meter.
    pub metered: bool,
}
impl Rack<'_> {
    /// Slots below each other, the first one here, as far as they fit above the
    /// bottom. An open one that finds no room behind the others comes first.
    pub fn show(
        &self,
        ui: &mut egui::Ui,
        first: Rect,
        bank: Range<usize>,
        bottom: f32,
        track: &Track,
    ) -> Option<Ask> {
        let fits = |top: f32| top + BELOW + HIGH <= bottom + 1.;
        let ahead = self.sends.expanded.range(bank.clone()).next();
        let ahead = ahead.map_or(0, |n| n - bank.start);
        let skip = !fits(first.top() + ROW * ahead as f32) && fits(first.top());
        let (mut place, mut ask) = (first, None);
        for n in bank.skip(if skip { ahead } else { 0 }) {
            if place.bottom() > bottom {
                break;
            }
            let open = self.sends.expanded.contains(&n) && fits(place.top());
            let look = tracks::Sent {
                level: self.levels.get(n).copied().unwrap_or_default(),
                metered: self.metered && !open,
                open,
            };
            ask = tracks::send(ui, place, track, n, self.paths, &look).or(ask);
            if open {
                let at = place.min + vec2(-2., BELOW);
                ask = self.controls(ui, at, place.width() < 50., track, n).or(ask);
            }
            place = place.translate(vec2(0., if open { OPEN } else { ROW }));
        }
        ask
    }
    fn controls(
        &self,
        ui: &mut egui::Ui,
        o: egui::Pos2,
        narrow: bool,
        track: &Track,
        slot: usize,
    ) -> Option<Ask> {
        let now = groups::resting(track.routing.sends.get(slot)?);
        let mark = track.props.mark.id().zip(now.mark.id());
        let at = |x: f32, y: f32, wide: f32, high: f32| {
            Rect::from_min_size(o + vec2(x, y), vec2(wide, high))
        };
        let (places, meter) = match narrow {
            false => (
                Places {
                    fader: at(3., 1., 13., 69.),
                    level: Some(at(36., 53., 35., 17.)),
                    mute: at(36., 35., 17., 17.),
                    pre: (at(54., 35., 17., 17.), "P"),
                    knob: (at(43., 6., 20., 20.), None),
                    knobs: [34., 53.].map(|x| (at(x, 7., 18., 16.), None)),
                },
                at(19., 8., 13., 62.),
            ),
            // The knobs stand above each other, and the level is in its hint.
            true => (
                Places {
                    fader: at(1., 1., 13., 69.),
                    level: None,
                    mute: at(24., 35., 17., 17.),
                    pre: (at(24., 53., 17., 17.), "P"),
                    knob: (at(23., 6., 20., 20.), None),
                    knobs: [1., 17.].map(|y| (at(24., y, 18., 16.), None)),
                },
                at(14., 6., 8., 62.),
            ),
        };
        let look = Controls {
            track,
            slot,
            now: &now,
            link: mark.and_then(|m| self.sends.links.get(&m)).copied(),
            origin: self.sends.main.origin,
        };
        // A drag belongs to this send alone, whatever comes into its slot.
        let whose = (mark, mark.is_none().then_some((self.track, slot)));
        let shown = ui.push_id(("open send", whose), |ui| {
            let mut touched = vec![];
            let ask = look.show(ui, &places, &mut touched);
            let level = self.levels.get(slot).copied().unwrap_or_default();
            if mix::show_meter(ui, meter, level.level, [level.clipped; 2]) {
                let every = window::click_keys(ui).alt;
                return Some(Ask::ClearSend { slot, every });
            }
            let moves = matches!(ask, Some(Ask::Send(..)));
            if touched.is_empty() && !moves {
                return ask;
            }
            Some(Ask::Hold {
                touched,
                origin: now.pan,
                ask: ask.map(Box::new),
            })
        });
        shown.inner
    }
}
/// The small meter in the button of a send, in segments.
pub(in crate::desktop) fn small_meter(ui: &egui::Ui, at: Rect, meter: SendMeter) {
    let p = ui.painter();
    p.rect_filled(at.expand(1.), 0., WELL);
    let yellow = C::from_rgb(232, 196, 60);
    let steps = [
        (-48f32, NUMBER),
        (-24., NUMBER),
        (-12., NUMBER),
        (-3., yellow),
        (0., RED),
    ];
    let high = at.height() / steps.len() as f32;
    for (side, level) in meter.level.into_iter().enumerate() {
        for (n, (from, ink)) in steps.into_iter().enumerate() {
            let top = from == 0. && meter.clipped;
            let lit = top || level >= 10f32.powf(from / 20.);
            let place = Rect::from_min_size(
                pos2(
                    at.left() + 3. * side as f32 + 0.25,
                    at.bottom() - high * (n + 1) as f32 + 0.4,
                ),
                vec2(2.5, high - 0.8),
            );
            let ink = if lit { ink } else { ink.gamma_multiply(0.22) };
            p.rect_filled(place, 0., ink);
        }
    }
}
/// What a right click on the meter of a track offers.
pub(in crate::desktop) fn meter_menu(press: &egui::Response, metered: bool) -> Option<Ask> {
    let mut ask = None;
    egui::Popup::context_menu(press).show(|ui| {
        let mut on = metered;
        if ui.checkbox(&mut on, preferences::SEND_METERS).changed() {
            ask = Some(Ask::SendMeters(on));
            ui.close();
        }
    });
    ask
}

impl Studio {
    /// Opens or closes the views of these sends, in both windows.
    fn expand_sends(&mut self, slots: Range<usize>, on: bool) {
        for n in slots {
            match on {
                true => self.sends.expanded.insert(n),
                false => self.sends.expanded.remove(&n),
            };
        }
    }
    /// Opens sends A-E or all behind them in the window that is seen. Nothing would
    /// be seen of their controls in a rack that is closed.
    fn show_bank(&mut self, first: bool) {
        let (edit, mix) = (&mut self.show, &mut self.mixer_show);
        *match (self.view, first) {
            (mix::View::Edit, true) => &mut edit.sends,
            (mix::View::Edit, false) => &mut edit.more_sends,
            (mix::View::Mix, true) => &mut mix.sends,
            (mix::View::Mix, false) => &mut mix.more_sends,
        } = true;
    }
    /// A click on the selector of a send, alone or for all that stand with it.
    pub(in crate::desktop) fn flip_send(&mut self, slot: usize, bank: bool) {
        let first = slot - slot % BANK;
        let slots = match bank {
            true => first..first + BANK,
            false => slot..slot + 1,
        };
        self.expand_sends(slots, !self.sends.expanded.contains(&slot));
    }
    /// View > Expanded Sends.
    pub(in crate::desktop) fn expanded_menu(&mut self, ui: &mut egui::Ui) {
        for n in 0..NAMED {
            let mut on = self.sends.expanded.contains(&n);
            let name = format!("Send {}", tracks::letter(n));
            if !ui.checkbox(&mut on, name).changed() {
                continue;
            }
            self.expand_sends(n..n + 1, on);
            if on {
                self.show_bank(n < BANK);
            }
        }
        ui.separator();
        if ui.button("All").clicked() {
            ui.close();
            let tracks = self.doc.iter().flat_map(|d| &d.tracks);
            let most = tracks.map(|t| t.routing.sends.len()).max().unwrap_or(0);
            self.expand_sends(0..most.next_multiple_of(BANK).max(NAMED), true);
            self.show_bank(true);
            self.show_bank(false);
        }
        if ui.button("None").clicked() {
            ui.close();
            self.sends.expanded.clear();
        }
    }
}

#[cfg(test)]
#[path = "send_views_tests.rs"]
mod tests;
