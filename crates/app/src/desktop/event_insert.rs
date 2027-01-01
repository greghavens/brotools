//! MIDI Event List insertion. Capture the position when the user opens the entry.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Location {
    Edit,
    Playback,
    Grid,
}

struct Existing {
    at: usize,
    seen: Arc<Vec<Event>>,
    outputs: Vec<brotools_surface::Speaks>,
    chosen: Option<usize>,
    sent: bool,
}
pub(super) struct Message {
    existing: Option<Existing>,
    pub send: bool,
    owner: Owner,
    pub tick: u64,
    pub kind: Kind,
    pub channel: u8,
    pub value: i32,
    pub key: u8,
    pub hex: String,
    pub error: String,
}

impl Message {
    pub fn show(&mut self, ui: &mut egui::Ui) {
        ui.set_width(290.);
        let name = KINDS
            .iter()
            .find(|k| k.0 == self.kind)
            .map_or("Controller", |k| k.1);
        if self.existing.is_some() {
            ui.heading("Edit System Exclusive");
            ui.label(format!("Start tick {}", self.tick));
        } else {
            ui.heading(format!("Insert {name}"));
            ui.horizontal(|ui| {
                ui.label("Start tick");
                ui.add(egui::DragValue::new(&mut self.tick));
            });
        }
        if self.kind == Kind::Exclusive {
            ui.label("Hex data including manufacturer ID, without F0 or F7");
            let changed = ui
                .add(egui::TextEdit::singleline(&mut self.hex).char_limit(12288))
                .changed();
            if let Some(old) = &mut self.existing {
                if changed {
                    old.sent = false;
                }
                if ui.button("Scan Outputs").clicked() {
                    old.chosen = None;
                    old.sent = false;
                    old.outputs.clear();
                    match brotools_surface::speakers() {
                        Ok(ports) => {
                            old.outputs = ports;
                            self.error.clear();
                        }
                        Err(e) => self.error = e,
                    }
                }
                let name = old
                    .chosen
                    .and_then(|i| old.outputs.get(i))
                    .map_or("Choose output", |p| p.name.as_str());
                egui::ComboBox::from_id_salt("exclusive-output")
                    .selected_text(name)
                    .show_ui(ui, |ui| {
                        for (i, p) in old.outputs.iter().enumerate() {
                            if ui
                                .selectable_value(&mut old.chosen, Some(i), &p.name)
                                .changed()
                            {
                                old.sent = false;
                            }
                        }
                    });
                ui.label("Send transmits these bytes immediately. Apply only changes the session.");
                if ui
                    .add_enabled(old.chosen.is_some(), egui::Button::new("Send"))
                    .clicked()
                {
                    self.send = true;
                }
                if old.sent {
                    ui.label("Sent");
                }
            }
        } else {
            ui.horizontal(|ui| {
                ui.label("Channel");
                ui.add(egui::DragValue::new(&mut self.channel).range(1..=16));
            });
            ui.horizontal(|ui| {
                if let Kind::Control(n) = &mut self.kind {
                    ui.label("Controller");
                    ui.add(egui::DragValue::new(n).range(0..=127));
                } else if self.kind == Kind::Poly {
                    ui.label("Key");
                    ui.add(egui::DragValue::new(&mut self.key).range(0..=127));
                }
                ui.label(if self.kind == Kind::Program {
                    "Program"
                } else {
                    "Value"
                });
                let range = if self.kind == Kind::Bend {
                    -8192..=8191
                } else {
                    0..=127
                };
                ui.add(egui::DragValue::new(&mut self.value).range(range));
            });
        }
        if !self.error.is_empty() {
            ui.colored_label(RED, &self.error);
        }
    }
    pub fn editing(&self) -> bool {
        self.existing.is_some()
    }
    fn event(&self) -> Result<Event> {
        let value = || {
            u8::try_from(self.value)
                .ok()
                .filter(|v| *v < 128)
                .ok_or("value must be 0 through 127")
        };
        let (status, data) = match self.kind {
            Kind::Note => return Err("use Insert Note".into()),
            Kind::Program => (0xc0, vec![value()?]),
            Kind::Mono => (0xd0, vec![value()?]),
            Kind::Poly => (0xa0, vec![self.key, value()?]),
            Kind::Control(n) => (0xb0, vec![n, value()?]),
            Kind::Bend => {
                if !(-8192..=8191).contains(&self.value) {
                    return Err("pitch bend is out of range".into());
                }
                let bend = self.value + 8192;
                (0xe0, vec![(bend & 127) as u8, (bend >> 7) as u8])
            }
            Kind::Exclusive => {
                let mut data = Vec::new();
                for pair in self.hex.split_whitespace() {
                    if pair.len() != 2 || !pair.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err("enter two hex digits per byte, separated by spaces".into());
                    }
                    let byte = u8::from_str_radix(pair, 16)?;
                    if byte > 127 {
                        return Err("use only data bytes 00 to 7F".into());
                    }
                    data.push(byte);
                }
                if data.is_empty() || data.len() > 4096 || (data[0] == 0 && data.len() < 3) {
                    return Err("supply a manufacturer ID and at most 4096 data bytes".into());
                }
                data.push(0xf7);
                (0xf0, data)
            }
        };
        let status = if status == 0xf0 {
            status
        } else {
            if !(1..=16).contains(&self.channel) {
                return Err("invalid MIDI channel".into());
            }
            status | (self.channel - 1)
        };
        Ok(Event {
            tick: self.tick,
            status,
            meta: None,
            data,
            was: None,
        })
    }
}
impl Studio {
    pub(super) fn entry_tick(&self, bars: &Bars) -> Option<u64> {
        let frame = match self.event_list.location {
            Location::Edit => return self.event_insertion(bars),
            Location::Playback => self.cursor,
            Location::Grid => self.score.snap(
                self.cursor,
                self.doc.as_ref()?.sample_rate,
                self.grid_value(),
            ),
        };
        (frame >= bars.frame(0)).then(|| bars.tick(frame))
    }
    pub(super) fn edit_exclusive(&mut self, seen: Arc<Vec<Event>>, at: usize) -> Result<()> {
        let event = &seen[at];
        let data = event
            .data
            .strip_suffix(&[0xf7])
            .filter(|d| {
                event.status == 0xf0
                    && !d.is_empty()
                    && d.len() <= 4096
                    && d.iter().all(|&b| b <= 127)
                    && (d[0] != 0 || d.len() >= 3)
            })
            .ok_or("only complete SysEx messages up to 4096 data bytes can be edited")?;
        let hex = data
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        self.event_list.dialog = Some(Dialog::Message(Message {
            owner: self.event_list.owner(),
            tick: event.tick,
            kind: Kind::Exclusive,
            channel: 1,
            key: 0,
            value: 0,
            hex,
            error: String::new(),
            send: false,
            existing: Some(Existing {
                at,
                seen,
                outputs: Vec::new(),
                chosen: None,
                sent: false,
            }),
        }));
        Ok(())
    }
    pub(super) fn send_exclusive(&self, track: usize, message: &mut Message) -> Result<()> {
        self.events_free()?;
        self.owns(message.owner, track)?;
        let event = message.event()?;
        let old = message
            .existing
            .as_mut()
            .ok_or("choose an existing event")?;
        old.sent = false;
        if !self
            .track_events(track)
            .is_some_and(|v| Arc::ptr_eq(&v, &old.seen))
        {
            return Err("the track changed".into());
        }
        let port = old
            .chosen
            .and_then(|i| old.outputs.get(i))
            .ok_or("choose a MIDI output")?;
        port.send_exclusive(&event.data[..event.data.len() - 1])?;
        old.sent = true;
        Ok(())
    }
    pub(super) fn begin_message(&mut self, kind: Kind) -> Result<()> {
        self.events_free()?;
        let bars = self.event_bars(self.doc.as_ref().ok_or("open a session")?);
        let tick = self
            .entry_tick(&bars)
            .ok_or("the insertion is before the first bar")?;
        let owner = self.event_list.owner();
        self.event_list.dialog = Some(Dialog::Message(Message {
            owner,
            existing: None,
            send: false,
            tick,
            kind,
            channel: 1,
            key: 60,
            value: 0,
            hex: String::new(),
            error: String::new(),
        }));
        Ok(())
    }
    pub(super) fn insert_message(&mut self, track: usize, message: &Message) -> Result<()> {
        self.events_free()?;
        self.owns(message.owner, track)?;
        let event = message.event()?;
        let before = self.track_events(track).ok_or("choose a MIDI track")?;
        if let Some(old) = &message.existing {
            if !Arc::ptr_eq(&before, &old.seen) {
                return Err("the track changed".into());
            }
            self.note_choice();
            self.edit_midi(|doc| {
                doc.replace_exclusive(track, old.at, event.data)?;
                Ok(BTreeSet::new())
            })?;
            self.events_moved(track, &before, vec![], vec![], Some((old.at, old.at)));
            return Ok(());
        }
        self.note_choice();
        let mut at = 0;
        self.edit_midi(|d| {
            at = d.insert_message(track, event)?;
            Ok(BTreeSet::new())
        })?;
        self.events_moved(track, &before, vec![], vec![at], None);
        if let Some(table) = self.event_table(track)
            && let Some(row) = table.find(at)
        {
            self.choose_event(track, table.rows[row], None);
            self.event_list.goto = Some((row, Goto::Show));
        } else {
            self.status = "Inserted MIDI event · hidden by the view filter".into();
        }
        Ok(())
    }
}
