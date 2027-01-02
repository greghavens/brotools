//! Offline extraction from the active audio playlist. No samples are retained
//! after analysis and the source recordings are never modified.
use crate::{
    Clip, Emphasis, Kind, MediaPool, Pan, Recorded, Result, Session, Track, Watch, apart,
    midi::{MidiTrack, NoteEdit, Score},
};
use std::{collections::BTreeSet, ops::Range, path::Path, sync::atomic::AtomicBool};
mod melody;
pub(crate) use melody::frequency;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Extraction {
    #[default]
    Melodic,
    /// The MIDI note to strike at each attack.
    Percussive(u8),
}

struct Found {
    start: u64,
    end: u64,
    key: u8,
    level: f32,
}

fn limit(n: usize) -> Result<()> {
    if n > 100_000 {
        return Err("too many notes to extract together".into());
    }
    Ok(())
}

fn hits(
    sources: &[Recorded],
    range: Range<u64>,
    rate: u32,
    key: u8,
    watch: &Watch,
) -> Result<Vec<Found>> {
    if key > 127 {
        return Err("choose a percussion key from 0 to 127".into());
    }
    let mut all = Vec::new();
    let second = u64::from(rate);
    let mut first = range.start;
    let stop = AtomicBool::new(false);
    while first < range.end {
        let end = (first + 2 * second).min(range.end);
        // Provide context on both sides and claim only the attacks within this page.
        let span =
            first.saturating_sub(second / 10).max(range.start)..(end + second / 10).min(range.end);
        for source in sources {
            watch.go_on()?;
            let hits = source.transients_in(&span, rate, Emphasis::Full, &stop)?;
            all.extend(
                hits.into_iter()
                    .filter(|hit| (first..end).contains(&hit.at)),
            );
            limit(all.len())?;
        }
        first = end;
    }
    all.sort_by_key(|t| t.at);
    apart(&mut all, rate, |t| t.at);
    Ok(all
        .into_iter()
        .map(|hit| Found {
            start: hit.at,
            end: (hit.at + second / 10).min(range.end),
            key,
            level: hit.strength,
        })
        .collect())
}

struct Analysis<'a> {
    path: &'a Path,
    pool: &'a MediaPool,
    rate: u32,
    mode: Extraction,
    watch: &'a Watch,
}
impl Analysis<'_> {
    fn part(&self, clip: &Clip, range: Range<u64>) -> Result<Vec<Found>> {
        self.watch.go_on()?;
        if clip.live().is_some() {
            return Err("render live Elastic Audio before extracting notes".into());
        }
        let sounds = self.pool.sounds(self.path, self.rate, clip)?;
        let sources = sounds.iter().map(|s| s.source()).collect::<Vec<_>>();
        let from = clip.offset + (range.start - clip.start);
        let to = clip.offset + (range.end - clip.start);
        let mut found = match self.mode {
            Extraction::Melodic => melody::detect(&sources, from..to, self.rate, self.watch)?,
            Extraction::Percussive(key) => hits(&sources, from..to, self.rate, key, self.watch)?,
        };
        for f in &mut found {
            f.start = range.start + (f.start - from);
            f.end = range.start + (f.end - from);
        }
        Ok(found)
    }
}

/// Resolve overlaps of the same key before writing any event. Two attacks
/// falling on the same tick are one strike with the stronger velocity.
fn timed(mut found: Vec<Found>, score: &Score) -> Result<Vec<NoteEdit>> {
    found.sort_by_key(|f| (f.key, f.start));
    let mut notes = Vec::<NoteEdit>::new();
    for f in found {
        if f.start < score.start() {
            return Err("move the song start before the audio first".into());
        }
        let tick = score.tick_at_frame(f.start)?;
        let end = score.tick_at_frame(f.end)?;
        let length = end.saturating_sub(tick).max(1);
        let velocity = (f.level.sqrt() * 127.).round().clamp(1., 127.) as u8;
        if let Some(prev) = notes.last_mut()
            && prev.key == f.key
        {
            if prev.tick == tick {
                prev.length = prev.length.max(length);
                prev.velocity = prev.velocity.max(velocity);
                continue;
            }
            prev.length = prev.length.min(tick - prev.tick);
        }
        notes.push(NoteEdit {
            channel: 0,
            key: f.key,
            tick,
            length,
            velocity,
        });
    }
    notes.sort_by_key(|n| n.tick);
    Ok(notes)
}

impl Session {
    /// One instrument track per selected audio track, each placed alongside
    /// its source. The caller must prepare the media and run this off-thread.
    pub fn extract_midi(
        &mut self,
        path: &Path,
        pool: &MediaPool,
        chosen: &BTreeSet<usize>,
        mode: Extraction,
        watch: &Watch,
    ) -> Result<BTreeSet<usize>> {
        watch.go_on()?;
        if chosen.is_empty()
            || chosen
                .iter()
                .any(|&t| self.tracks.get(t).is_none_or(|t| t.kind() != Kind::Audio))
        {
            return Err("select audio tracks to extract MIDI".into());
        }
        if !(8000..=768000).contains(&self.sample_rate) {
            return Err("unsupported analysis rate".into());
        }
        let work = Analysis {
            path,
            pool,
            rate: self.sample_rate,
            mode,
            watch,
        };
        // A format-zero sequence can only have one track. Refuse malformed
        // clocks before promoting it to a shared format-one timeline.
        Score::compile(self)?;
        let before = self.clone();
        self.staged(|doc| {
            let count = doc.tracks.len();
            let mut names = doc.names();
            let mut anchors = Vec::new();
            let ppq = doc.ppq().unwrap_or(480);
            if let Some(midi) = doc.tracks.iter_mut().find_map(|t| t.midi.as_mut())
                && midi.format == 0
            {
                midi.format = 1;
            }
            let mut total = 0;
            for (number, &i) in chosen.iter().enumerate() {
                let source = &doc.tracks[i];
                source.thawed()?;
                let mut all = vec![];
                let pieces = source.clips.iter().zip(source.audible_parts());
                let count = pieces.len().max(1);
                for (index, (clip, parts)) in pieces.enumerate() {
                    watch.reach(
                        (number as f32 + index as f32 / count as f32) / chosen.len() as f32,
                    )?;
                    if !clip.muted {
                        for part in parts {
                            let found = work.part(clip, part)?;
                            total += found.len();
                            limit(total)?;
                            all.extend(found);
                        }
                    }
                }
                if all.is_empty() {
                    return Err(format!(
                        "{} has no clear notes or attacks in this mode",
                        source.name
                    )
                    .into());
                }
                let title = format!("{} MIDI", source.name);
                let name = std::iter::once(title.clone())
                    .chain((2..).map(|n| format!("{title} {n}")))
                    .find(|name| names.insert(name.clone()))
                    .ok_or("no free MIDI track name")?;
                let mut output = Track::blank(&name);
                output.props.within = source.props.within;
                output.pan = Some(Pan {
                    left: -1.,
                    right: Some(1.),
                    center: doc.pan_depth.decibels(),
                });
                output.midi = Some(MidiTrack::empty(ppq, &name));
                let index = doc.tracks.len();
                anchors.push(doc.sides(i).last().copied().unwrap_or(i));
                doc.tracks.push(output);
                let edits = timed(all, &Score::compile(doc)?)?
                    .into_iter()
                    .map(|note| (None, Some(note)))
                    .collect::<Vec<_>>();
                doc.edit_notes(index, &edits)?;
                doc.show_note_clips(index, true)?;
            }
            doc.settle_note_clips(Some(&before))?;
            let new = doc.weave(count, &anchors);
            doc.check_mix()?;
            watch.reach(1.)?;
            Ok(new)
        })
    }
}

impl Session {
    /// An independent MIDI clipboard in ticks relative to the earliest clip.
    /// Clip List material may not be present in the open session's media pool.
    pub fn audio_as_midi(
        &self,
        path: &Path,
        pool: &mut MediaPool,
        clips: &[Clip],
        mode: Extraction,
        watch: &Watch,
    ) -> Result<Vec<NoteEdit>> {
        watch.go_on()?;
        if clips.is_empty() || clips.iter().any(Clip::holds_notes) {
            return Err("choose one or more audio clips".into());
        }
        let rate = self.sample_rate;
        if !(8000..=768000).contains(&rate) {
            return Err("unsupported analysis rate".into());
        }
        let score = if self.ppq().is_some() {
            Score::compile(self)?
        } else {
            // Use the clock a first MIDI instrument will get, even in manual tempo.
            let mut temp = self.clone();
            let mut blank = Track::blank("MIDI");
            blank.midi = Some(MidiTrack::empty(480, "MIDI"));
            temp.tracks.push(blank);
            Score::compile(&temp)?
        };
        let mut found = vec![];
        let first = clips
            .iter()
            .map(|c| c.start)
            .min()
            .ok_or("choose audio clips")?;
        let start = first.max(score.start());
        let mut checked = BTreeSet::new();
        for (index, clip) in clips.iter().enumerate() {
            watch.reach(index as f32 / clips.len() as f32)?;
            for (file, hash) in clip.files() {
                if checked.insert((file, hash)) {
                    let file = crate::parent(path).join(file).canonicalize()?;
                    pool.open(file, rate, hash, true)?;
                }
            }
            let work = Analysis {
                path,
                pool,
                rate,
                mode,
                watch,
            };
            let mut notes = work.part(clip, clip.start..clip.end())?;
            for note in &mut notes {
                note.start = (note.start - first)
                    .checked_add(start)
                    .ok_or("audio starts too late")?;
                note.end = (note.end - first)
                    .checked_add(start)
                    .ok_or("audio ends too late")?;
            }
            limit(found.len() + notes.len())?;
            found.extend(notes);
        }
        if found.is_empty() {
            return Err("no clear notes or attacks in this mode".into());
        }
        let origin = score.tick_at_frame(start)?;
        let mut notes = timed(found, &score)?;
        for note in &mut notes {
            note.tick -= origin;
        }
        watch.reach(1.)?;
        Ok(notes)
    }
}
