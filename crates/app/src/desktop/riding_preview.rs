//! Preview and capture live in the mixer and survive transport stops.
//! Only Punch starts an acknowledged automation pass.
use super::*;

pub(super) type Values = BTreeMap<(usize, What), At>;
#[derive(Clone, Default)]
pub(in crate::desktop) struct Memory {
    pub enabled: bool,
    pub suspended: bool,
    pub(super) preview: Values,
    pub(super) since: u64,
    captured: Values,
    prime: Values,
}
#[derive(Clone, Copy)]
pub(in crate::desktop) enum Recall {
    Preview,
    Capture,
    PunchPreview,
    PunchCapture,
}
impl Memory {
    pub fn previewed(&self) -> bool {
        !self.preview.is_empty()
    }
    pub fn auditioning(&self) -> bool {
        self.active() && self.previewed()
    }
    pub fn captured(&self) -> bool {
        !self.captured.is_empty()
    }
    pub(super) fn active(&self) -> bool {
        self.enabled && !self.suspended
    }
    pub(in crate::desktop) fn sounds(&self) -> bool {
        !self.prime.is_empty() || self.active() && self.previewed()
    }
    pub(super) fn isolated(&self, i: usize, w: What) -> bool {
        self.preview.contains_key(&(i, w))
    }
    pub(super) fn remap(&mut self, to: impl Fn(usize, What) -> Option<(usize, What)>) {
        for bank in [&mut self.preview, &mut self.captured, &mut self.prime] {
            *bank = std::mem::take(bank)
                .into_iter()
                .filter_map(|((i, w), v)| Some((to(i, w)?, v)))
                .collect();
        }
    }
}
impl Riding {
    pub(super) fn eligible(&self, doc: &Session, i: usize, w: What, read: bool) -> bool {
        let Some(track) = doc.tracks.get(i) else {
            return false;
        };
        doc.is_active(i)
            && !track.is_automation_off()
            && w.is_there(track)
            && !w.is_frozen(track)
            && self.bar(doc, i, w).is_none()
            && (read || self.mode(doc, i).writes())
            && (w != What::Mute || track.take.is_none() || doc.chosen()[i])
    }
    pub(super) fn audition(&self, doc: &Session, i: usize, w: What) -> Option<At> {
        let m = &self.memory;
        let value = m
            .preview
            .get(&(i, w))
            .filter(|_| m.active())
            .or_else(|| m.prime.get(&(i, w)))?;
        self.eligible(doc, i, w, false).then_some(*value)
    }
    pub(in crate::desktop) fn prune_memory(&mut self, doc: &Session) {
        for preview in [true, false] {
            let mut bank = if preview {
                std::mem::take(&mut self.memory.preview)
            } else {
                std::mem::take(&mut self.memory.prime)
            };
            bank.retain(|&(i, w), _| self.eligible(doc, i, w, false));
            if preview {
                self.memory.preview = bank;
            } else {
                self.memory.prime = bank;
            }
        }
    }
    pub(super) fn stage_preview(&self, doc: &Session, out: &mut Session) {
        for &(i, w) in self.memory.preview.keys().chain(self.memory.prime.keys()) {
            let Some(value) = self.audition(doc, i, w) else {
                continue;
            };
            let track = &mut out.tracks[i];
            match value {
                At::Trim(gain) => w.give_pass(
                    track,
                    Line::Volume((
                        1.,
                        Points::from([GainPoint {
                            frame: 0,
                            gain,
                            step: true,
                        }]),
                    )),
                    true,
                ),
                _ => w.stand(track, value),
            }
        }
    }
    pub(super) fn restore_primes(&mut self) {
        for hold in self.holds.iter().filter(|h| h.fresh && h.primed) {
            self.memory
                .prime
                .insert((hold.track, hold.what), hold.level);
        }
    }
    pub(super) fn prime_pass(&mut self, doc: &Session, at: u64) -> bool {
        if self.spent || self.memory.prime.is_empty() {
            return false;
        }
        let mut any = false;
        for ((i, w), value) in std::mem::take(&mut self.memory.prime) {
            if self.eligible(doc, i, w, false) && !self.is_held(i, w) && !self.memory.isolated(i, w)
            {
                self.hold(doc, i, w, value, at);
                if let Some(hold) = self.holds.last_mut() {
                    hold.primed = true;
                }
                any = true;
            }
        }
        any
    }
}
impl Studio {
    pub(in crate::desktop) fn release_preview(&mut self, track: usize) {
        let m = &mut self.riding.memory;
        let before = m.preview.len();
        m.preview.retain(|&(i, _), _| i != track);
        if m.preview.len() != before {
            self.ready_writes();
            self.mix();
            self.update_inserts();
        }
    }
    pub(super) fn isolate(&mut self, values: Values) {
        if values.is_empty() {
            return;
        }
        self.hold_back(|_, _, i, w| values.contains_key(&(i, w)));
        if !self.riding.memory.previewed() {
            self.riding.memory.since = self.riding.place.map_or(self.cursor, |p| p.0);
        }
        for (&key, &value) in &values {
            self.riding.memory.prime.remove(&key);
            self.riding.memory.preview.insert(key, value);
        }
        self.mix();
        self.update_inserts();
    }
    pub(super) fn preview_touch(&mut self, i: usize, what: What) -> bool {
        if !self.riding.memory.enabled || self.taken() {
            return false;
        }
        let Some(doc) = self.doc.as_ref() else {
            return false;
        };
        if self.riding.memory.suspended {
            return self.riding.memory.isolated(i, what);
        }
        if !self.riding.eligible(doc, i, what, false) {
            return false;
        }
        if self.riding.memory.isolated(i, what) {
            return true;
        }
        let rows = self.riding.participants(doc, i, what);
        let values = rows
            .into_iter()
            .filter_map(|n| {
                let w = what.led(&doc.tracks[i], &doc.tracks[n])?;
                if !self.riding.eligible(doc, n, w, false) {
                    return None;
                }
                Some((
                    (n, w),
                    self.riding
                        .own(doc, n, w, self.riding.place.map_or(self.cursor, |p| p.0))?,
                ))
            })
            .collect();
        self.isolate(values);
        true
    }
    pub(in crate::desktop) fn recall_automation(&mut self, act: Recall, keys: egui::Modifiers) {
        if self.taken() || self.asked() {
            self.status = "Finish recording or close the dialog first".into();
            return;
        }
        self.advance();
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let at = self.riding.place.map_or(self.cursor, |p| p.0);
        let selected = (keys.alt && keys.shift).then(|| self.chosen());
        let includes = |i| selected.as_ref().is_none_or(|s| s.contains(&i));
        let all = |read| {
            let mut result = Values::new();
            for (i, track) in doc.tracks.iter().enumerate().filter(|(i, _)| includes(*i)) {
                for w in What::lanes(track) {
                    if self.riding.eligible(doc, i, w, read)
                        && let Some(value) = self.riding.own(doc, i, w, at)
                    {
                        result.insert((i, w), value);
                    }
                }
            }
            result
        };
        match act {
            Recall::Preview => {
                let values = keys.alt.then(|| all(false));
                let m = &mut self.riding.memory;
                if keys.command && m.enabled {
                    m.suspended = !m.suspended;
                } else if let Some(values) = values {
                    m.enabled = true;
                    m.suspended = false;
                    self.isolate(values);
                } else {
                    m.enabled = !m.enabled;
                    m.suspended = false;
                    m.preview.clear();
                }
            }
            Recall::Capture => {
                let captured = if keys.alt {
                    all(true)
                } else if self.riding.memory.active() {
                    self.riding.memory.preview.clone()
                } else {
                    self.riding
                        .holds
                        .iter()
                        .filter(|h| h.open && !h.fresh)
                        .map(|h| ((h.track, h.what), h.heard))
                        .collect()
                };
                if captured.is_empty() {
                    self.status = "No writing or previewed values to capture".into();
                    return;
                }
                self.riding.memory.captured = captured;
                self.status = "Automation captured".into();
                return;
            }
            Recall::PunchPreview | Recall::PunchCapture => {
                let preview = matches!(act, Recall::PunchPreview);
                let from = if preview {
                    &self.riding.memory.preview
                } else {
                    &self.riding.memory.captured
                };
                let mut values = from.clone();
                let include_read = keys.alt && !preview && !self.riding.memory.enabled;
                values.retain(|&(i, w), v| {
                    if !includes(i) || !self.riding.eligible(doc, i, w, include_read) {
                        return false;
                    }
                    if let At::Trim(by) = *v
                        && let Some(Line::Volume(line)) = w.line(&doc.tracks[i])
                    {
                        return peak(&line) * by <= MOST * MOST;
                    }
                    true
                });
                if values.is_empty() {
                    self.status = "No eligible automation values to punch".into();
                    return;
                }
                if !preview && self.riding.memory.enabled {
                    self.riding.memory.suspended = false;
                    self.isolate(values);
                    return;
                }
                self.hold_back(|_, _, i, w| values.contains_key(&(i, w)));
                self.commit_pending_mix();
                let Some(doc) = self.doc.as_mut() else {
                    return;
                };
                let before = doc.clone();
                for &(i, _) in values.keys() {
                    let mode = &mut doc.tracks[i].props.automation.mode;
                    if *mode != AutomationMode::Write {
                        *mode = AutomationMode::Latch;
                    }
                }
                if *doc != before {
                    self.history.record(before);
                    self.recovery.changed();
                }
                if preview {
                    self.riding.memory.preview.clear();
                    self.riding.memory.enabled = false;
                    self.riding.memory.suspended = false;
                }
                self.riding.memory.prime.extend(values);
                if self.rides()
                    && let Some(doc) = self.doc.as_ref()
                {
                    self.riding.prime_pass(doc, at);
                }
            }
        }
        self.ready_writes();
        self.mix();
        self.update_inserts();
    }
}
