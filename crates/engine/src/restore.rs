//! Back to how notes and clips were played, or make what they are now count as that.
use super::*;
use midi::Played;
use std::collections::BTreeSet;

/// What to bring back, or to keep for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Performed {
    /// Where notes and clips begin.
    pub timing: bool,
    pub duration: bool,
    pub velocity: bool,
    pub pitch: bool,
}
impl Performed {
    fn check(self) -> Result<()> {
        match self.timing || self.duration || self.velocity || self.pitch {
            true => Ok(()),
            false => Err("choose what to restore or flatten".into()),
        }
    }
}

impl Session {
    /// Undo what Quantize, Change Velocity, Change Duration and Transpose did to
    /// these notes. Without `duration`, notes keep their ends.
    pub fn restore_notes(&mut self, notes: &Notes, what: Performed) -> Result<Notes> {
        what.check()?;
        self.perform_on(notes, |name, _, sheet, all| {
            for &n in all {
                let note = &mut sheet.notes[n];
                let Some(was) = note.was.as_deref().cloned() else {
                    continue;
                };
                let (long, began) = (note.stop - note.start, note.start);
                if what.timing {
                    let start = note.start.checked_add_signed(was.start.unwrap_or(0));
                    note.start = start.ok_or_else(|| {
                        format!("a note on {name} was played ahead of the first bar")
                    })?;
                }
                note.stop = match what.duration {
                    true => note.start.checked_add(was.length.unwrap_or(long)),
                    // One without a length was never heard, and stays so.
                    false
                        if note.start != began && (long == 0 || note.stop <= note.start) =>
                    {
                        let text = "has no end behind the place it was played at. Restore the duration too";
                        return Err(format!("a note on {name} {text}").into());
                    }
                    false => Some(note.stop),
                }
                .ok_or("the notes go past the end of time")?;
                if what.velocity {
                    note.velocity = was.velocity.unwrap_or(note.velocity);
                    if let Some(release) = was.release {
                        // A note on without velocity ends notes, but has none.
                        let status = if release > 0 { 0x80 } else { note.off.0 };
                        note.off = (status, release);
                    }
                }
                if what.pitch {
                    let key = i32::from(note.key.1) + i32::from(was.key.unwrap_or(0));
                    note.key.1 = u8::try_from(key).ok().filter(|k| *k < 128).ok_or_else(|| {
                        format!("a note on {name} would be out of the range of MIDI notes")
                    })?;
                }
            }
            Ok(())
        })
    }
    /// Let Restore Performance come back to what these notes are now.
    pub fn flatten_notes(&mut self, notes: &Notes, what: Performed) -> Result<Notes> {
        what.check()?;
        self.perform_on(notes, |_, _, sheet, all| {
            for &n in all {
                let note = &mut sheet.notes[n];
                let Some(was) = note.was.take() else { continue };
                let left = Played {
                    muted: was.muted,
                    start: was.start.filter(|_| !what.timing),
                    length: was.length.filter(|_| !what.duration),
                    velocity: was.velocity.filter(|_| !what.velocity),
                    release: was.release.filter(|_| !what.velocity),
                    key: was.key.filter(|_| !what.pitch),
                };
                note.was = left.boxed();
            }
            Ok(())
        })
    }
    /// How far each clip goes to where it was ahead of Quantize.
    pub fn restore_moves(&self, clips: &Clips) -> Result<ClipMoves> {
        let mut moves = ClipMoves::new();
        for (_, members) in self.objects(clips)? {
            let all = members.iter().map(|&c| Ok(self.clip(c)?.props.moved));
            let all = all.collect::<Result<BTreeSet<_>>>()?;
            if all.len() > 1 {
                let text = "the clips of a group were quantized apart. Ungroup them first";
                return Err(text.into());
            }
            let by = all.first().copied().unwrap_or(0);
            let by = by.checked_neg().ok_or("clips exceed the timeline")?;
            moves.extend(members.into_iter().map(|c| (c, by)));
        }
        Ok(moves)
    }
    pub fn restore_audio(&mut self, clips: &Clips) -> Result<()> {
        self.displace_noted(&self.restore_moves(clips)?)
    }
    pub fn flatten_audio(&mut self, clips: &Clips) -> Result<()> {
        let whole = self.whole_clips(clips)?;
        for &at in &whole {
            self.tracks[at.0].thawed()?;
            self.clip(at)?.editable()?;
        }
        for (t, c) in whole {
            self.tracks[t].clips[c].props.moved = 0;
        }
        Ok(())
    }
}
