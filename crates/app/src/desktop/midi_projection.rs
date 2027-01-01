//! Event values after the same transformations used for playback.
//! Projection can reorder or omit events. Never use projected indices to edit.
use super::*;
use brotools_engine::midi::{Event, Score};

pub(super) struct Values {
    events: std::sync::Arc<Vec<Event>>,
    lengths: Vec<Option<u64>>,
}
impl Values {
    pub(super) fn read(doc: &Session, track: usize) -> Result<Self> {
        let (played, _) = doc.as_played()?;
        let events = played
            .tracks
            .get(track)
            .and_then(|t| t.midi.as_ref())
            .ok_or("choose a MIDI track")?
            .events
            .clone();
        let mut lengths = vec![None; events.len()];
        let score = Score::compile(&played)?;
        let notes = score.notes.get(track).ok_or("missing projected track")?;
        let tick = |index: usize| {
            events
                .get(index)
                .map(|e| e.tick)
                .ok_or("invalid projected event")
        };
        for n in notes {
            let start = tick(n.on)?;
            let end = n.off.map(tick).transpose()?;
            lengths[n.on] = end.map(|stop| stop.saturating_sub(start));
        }
        Ok(Self { events, lengths })
    }
    pub(super) fn row(&self, index: usize) -> String {
        let e = &self.events[index];
        let channel = if e.status < 0xf0 {
            format!("{:>2}", (e.status & 15) + 1)
        } else {
            "  ".into()
        };
        let data = match (e.status & 0xf0, e.data.as_slice()) {
            (0x90, [key, v, ..]) if *v != 0 => {
                let duration =
                    self.lengths[index].map_or_else(|| "unpaired".into(), |n| format!("{n} ticks"));
                format!("Note {key}   Velocity {v}   Length {duration}")
            }
            (0x80 | 0x90, [key, v, ..]) => format!("Release {key}   Velocity {v}"),
            (0xb0, [id, v, ..]) => format!("Controller {id}   Value {v}"),
            (0xe0, [low, high, ..]) => format!(
                "Pitch bend {}",
                i32::from(*low) + 128 * i32::from(*high) - 8192
            ),
            _ => format!(
                "Status {:02X}   Data {:02X?}{}",
                e.status,
                &e.data[..e.data.len().min(8)],
                if e.data.len() > 8 { "…" } else { "" }
            ),
        };
        format!("{:>12}   {channel}   {data}", e.tick)
    }
}

pub(super) struct Preview {
    mark: u64,
    revision: clip_list::Revision,
    values: std::result::Result<Values, String>,
}

impl Studio {
    pub(super) fn preview_midi(&mut self, track: usize) {
        let Some(doc) = &self.doc else { return };
        let Some(mark) = doc.tracks.get(track).and_then(|t| t.props.mark.id()) else {
            return;
        };
        self.editors.preview = Some(Preview {
            mark,
            revision: self.revision(),
            values: Values::read(doc, track).map_err(|e| e.to_string()),
        });
    }
    pub(super) fn projected_window(&mut self, ctx: &egui::Context) {
        let Some(mut preview) = self.editors.preview.take() else {
            return;
        };
        let Some(doc) = &self.doc else { return };
        let Some(track) = doc
            .tracks
            .iter()
            .position(|t| t.props.mark.id() == Some(preview.mark) && t.midi.is_some())
        else {
            return;
        };
        if preview.revision != self.revision() {
            preview.values = Values::read(doc, track).map_err(|e| e.to_string());
            preview.revision = self.revision();
        }
        let mut open = true;
        egui::Window::new("MIDI Playback Values")
            .open(&mut open)
            .default_size([560., 320.])
            .show(ctx, |ui| {
                ui.label(format!("{} · Read only", doc.tracks[track].name));
                match &preview.values {
                    Err(e) => {
                        ui.label(e);
                    }
                    Ok(v) if v.events.is_empty() => {
                        ui.label("No MIDI events to play.");
                    }
                    Ok(v) => {
                        ui.monospace("        Tick   Ch   Event");
                        egui::ScrollArea::both().id_salt(preview.mark).show_rows(
                            ui,
                            ui.text_style_height(&egui::TextStyle::Monospace),
                            v.events.len(),
                            |ui, rows| {
                                for i in rows {
                                    ui.monospace(v.row(i));
                                }
                            },
                        );
                    }
                }
            });
        if open {
            self.editors.preview = Some(preview);
        }
    }
}
