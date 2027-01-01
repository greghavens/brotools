//! Re-clock against a fixed picture or other reference, from sample zero.
//! Scale absolute positions once, so touching clips still meet on a sample.
use super::*;

struct Correction(i128);
impl Correction {
    fn scale(&self, n: i128) -> i128 {
        (n * self.0 + 500_000).div_euclid(1_000_000)
    }
    fn frame(&self, n: u64) -> Result<u64> {
        Ok(u64::try_from(self.scale(n.into()))?)
    }
    fn conductor(&self, doc: &mut Session) -> Result<()> {
        if let Some(song) = &mut doc.song {
            let song = Arc::make_mut(song);
            song.start = self.frame(song.start)?;
        }
        if let Some(micros) = doc.manual_tempo() {
            // The inactive conductor must remain available unchanged.
            return doc.set_manual_tempo(Some(self.scale(micros.into()) as u32));
        }
        let mut zero = false;
        let mut apply = |events: &mut [Event]| -> Result<()> {
            for e in events.iter_mut().filter(|e| e.meta == Some(0x51)) {
                zero |= e.tick == 0;
                let [a, b, c] = e.data.as_slice() else {
                    return Err("Invalid tempo event".into());
                };
                let micros = u32::from_be_bytes([0, *a, *b, *c]);
                let next = self.scale(micros.into());
                if !(1..=0xffffff).contains(&next) {
                    return Err("The corrected tempo would be outside the MIDI range".into());
                }
                e.data.copy_from_slice(&(next as u32).to_be_bytes()[1..]);
            }
            Ok(())
        };
        if let Some(song) = &mut doc.song {
            apply(&mut Arc::make_mut(song).events)?;
        }
        for m in doc.tracks.iter_mut().filter_map(|t| t.midi.as_mut()) {
            if m.events.iter().any(|e| e.meta == Some(0x51)) {
                apply(Arc::make_mut(&mut m.events).as_mut_slice())?;
            }
        }
        if !zero {
            doc.set_tempo(0, Some(self.scale(500000) as u32))?;
        }
        Ok(())
    }
    fn audio(&self, doc: &mut Session, project: &Path, pool: &mut MediaPool) -> Result<()> {
        let mut done = BTreeSet::new();
        for t in 0..doc.tracks.len() {
            if doc.tracks[t].midi.is_some() {
                continue;
            }
            for c in 0..doc.tracks[t].clips.len() {
                if done.contains(&(t, c)) {
                    continue;
                }
                let sides = doc.sides_of((t, c))?;
                let clip = &doc.tracks[t].clips[c];
                let start = self.frame(clip.start)?;
                let end = self.frame(clip.end())?;
                if end <= start {
                    return Err("The correction would erase a clip".into());
                }
                let file = i64::try_from(clip.offset)?;
                let zero = file - i64::try_from(clip.start)?;
                let goes = |at: i64| {
                    let frame = i128::from(at) - i128::from(zero);
                    let corrected = self.scale(frame.max(0)) + frame.min(0);
                    (corrected - i128::from(start) + i128::from(file)) as i64
                };
                let mut corners = Vec::new();
                for &(i, n) in &sides {
                    let old = &doc.tracks[i].clips[n];
                    let to = old
                        .corners()
                        .into_iter()
                        .map(|a| a.map(|at| self.scale(at)))
                        .collect::<Vec<_>>();
                    corners.push(to);
                }
                let bend = Bend {
                    start,
                    goes: &goes,
                    zero,
                    turns: &[],
                    sounds: &[],
                };
                doc.bend_clip(project, pool, (t, c), bend)?;
                for ((i, n), places) in sides.into_iter().zip(corners) {
                    let clip = &mut doc.tracks[i].clips[n];
                    if !done.insert((i, n)) || (clip.start, clip.end()) != (start, end) {
                        return Err("Paired clips would lose alignment".into());
                    }
                    clip.put_corners(&places)?;
                }
            }
        }
        Ok(())
    }
}
impl Session {
    /// Duration correction in parts per million. Positive values lengthen
    /// the session. As for time edits, settle against the previous session.
    pub fn reclock(&mut self, ppm: i32, project: &Path, pool: &mut MediaPool) -> Result<()> {
        if ppm == 0 {
            return Ok(());
        }
        if !(-2000..=2000).contains(&ppm) {
            return Err("Choose a drift correction within ±2000 ppm".into());
        }
        let correction = Correction(1_000_000 + i128::from(ppm));
        let frame = |at| correction.frame(at);
        self.staged(|doc| {
            let score = Score::compile(doc)?;
            let mut audio = BTreeSet::new();
            let mut notes = BTreeSet::new();
            for (t, track) in doc.tracks.iter().enumerate() {
                track.thawed()?;
                for c in &track.clips {
                    c.movable()?;
                    if c.holds_notes() {
                        notes.insert(t);
                    } else {
                        if c.props
                            .warp
                            .as_ref()
                            .is_some_and(|w| w.how != Elastic::Varispeed)
                        {
                            return Err(format!(
                                "Commit existing Elastic Audio on {} before re-clocking",
                                track.name
                            )
                            .into());
                        }
                        audio.insert(t);
                    }
                }
            }
            // Save the tick positions of mixed groups before moving audio.
            doc.carry_windows(&notes, &(0..0), Ok, &score)?;
            correction.conductor(doc)?;
            for (t, track) in doc.tracks.iter_mut().enumerate() {
                track.each_line(&mut |line| shift_line(line, &frame))?;
                if audio.contains(&t) {
                    track.props.elastic = Some(Elastic::Varispeed);
                    track.props.real_time = true;
                }
            }
            doc.on_all_lanes(|doc| correction.audio(doc, project, pool))?;
            doc.minimum_frames = doc.minimum_frames.map(frame).transpose()?;
            for loc in &mut doc.locations {
                if !loc.general.timeless {
                    loc.start = frame(loc.start)?;
                    loc.end = loc.end.map(frame).transpose()?;
                    if loc.end.is_some_and(|end| end <= loc.start) {
                        return Err("The correction would erase a memory selection".into());
                    }
                }
                if let Some([pre, post]) = loc.general.rolls {
                    loc.general.rolls = Some([frame(pre)?, frame(post)?]);
                }
            }
            doc.set_placed(0..doc.tracks.len());
            Score::compile(doc)?;
            Ok(())
        })
    }
}
