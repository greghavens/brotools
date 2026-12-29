//! Where bar 1 begins and what number it has: Move Song Start and Renumber
//! Bars.
use super::*;
use bars::{FAR, by, narrow, widen};
use midi::Score;
use song::{METER, meters};

/// The numbers that bars can have.
pub(super) const NUMBERS: std::ops::RangeInclusive<i64> = -999_999..=999_999;

/// What goes along with the song start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Along {
    /// Everything stays where it is heard, and only the bars are counted from
    /// another place. That is a whole number of bars away.
    Nothing,
    /// Meters, tempos, keys and MIDI tracks, and with `samples` the audio
    /// tracks and memory locations.
    Bars { samples: bool },
}

impl Session {
    /// Begin the bars at another sample, and give the first one this number.
    pub fn move_song_start(&mut self, to: u64, along: Along, number: Option<i64>) -> Result<()> {
        self.staged(|doc| {
            doc.tracks.iter().try_for_each(|t| t.thawed())?;
            let mut song = doc.gathered();
            song.number = number.unwrap_or(song.number);
            let from = song.start;
            let Along::Bars { samples } = along else {
                doc.put_song(song)?;
                return match to.cmp(&from) {
                    std::cmp::Ordering::Less => doc.start_earlier(to),
                    std::cmp::Ordering::Equal => Ok(()),
                    std::cmp::Ordering::Greater => doc.start_later(to),
                };
            };
            song.start = to;
            doc.put_song(song)?;
            // The automation of MIDI tracks is in samples.
            let tracks = doc.framed(true, samples);
            if to >= from {
                return doc.put_frames(0, to - from, &tracks, samples);
            }
            let lost = 0..from - to;
            for &i in &tracks {
                let track = &doc.tracks[i];
                if track.clips.iter().any(|c| c.start < lost.end) {
                    let name = &track.name;
                    return Err(format!("a clip on {name} would begin before the session").into());
                }
            }
            if samples && doc.locations.iter().any(|l| l.start < lost.end) {
                return Err("a memory location would lie before the session".into());
            }
            doc.take_frames(lost, &tracks, samples)
        })
    }
    /// Count from the closest bar behind the start. What is ahead of it goes,
    /// apart from what counts there.
    fn start_later(&mut self, to: u64) -> Result<()> {
        let mut song = self.gathered();
        let score = Score::compile(self)?;
        let all = meters(&song);
        let tick = score.tick_at_frame(to)?;
        let (from, meter) = all
            .range(..=tick)
            .next_back()
            .unwrap_or((&0, &Meter { beats: 4, unit: 4 }));
        let bar = u128::from(meter.bar(song.ppq));
        let bars = (u128::from(tick - from) * 128 + bar) / (bar * 2);
        let there = u128::from(*from) + (bars * bar).div_ceil(64);
        // A new meter begins a bar as well.
        let next = all.range(tick + 1..).next().map(|m| *m.0);
        let there = u64::try_from(there)?.min(next.unwrap_or(u64::MAX));
        if there == 0 {
            return Err(NEAR.into());
        }
        let cut = 0..there;
        let ahead = |(track, notes): (&Track, &Vec<midi::Note>)| {
            let midi = track.midi.as_ref();
            midi.is_some_and(|m| notes.iter().any(|n| cut.contains(&m.events[n.on].tick)))
        };
        let mut tracks = self.tracks.iter().zip(&score.notes);
        if let Some((track, _)) = tracks.find(|t| ahead(*t)) {
            let name = &track.name;
            return Err(format!("notes on {name} would lie ahead of the song start").into());
        }
        let signs = song.events.iter().filter(|e| e.meta == Some(METER));
        let sign = signs.take_while(|e| e.tick <= there).last().cloned();
        let heard = self.lasting(&cut)?;
        narrow(&mut song, &cut, true);
        if let Some(mut sign) = sign {
            song.events.retain(|e| e.meta != Some(METER) || e.tick > 0);
            sign.tick = 0;
            song.events.push(sign);
        }
        song.start = score.frame_at_tick(there)?;
        self.slide_ticks(cut, by(there, 0), true, true)?;
        self.put_song(song)?;
        self.sounds(&heard)
    }
    /// Count from a whole number of bars ahead of the start. They have the
    /// opening meter and tempo.
    fn start_earlier(&mut self, to: u64) -> Result<()> {
        let mut song = self.gathered();
        let score = Score::compile(self)?;
        let meter = meters(&song).get(&0).copied().unwrap_or_default();
        let bar = u128::from(meter.bar(song.ppq));
        // Samples and ticks, times what makes both whole.
        let sample = u128::from(song.ppq) * 1_000_000;
        let tick = u128::from(score.tempo_at_tick(0)) * u128::from(self.sample_rate);
        let ahead = |samples: u64| u128::from(samples) * sample * 64;
        let long = bar * tick;
        let most = ahead(song.start) / long;
        let bars = ((ahead(song.start - to) * 2 + long) / (long * 2)).min(most);
        if bars == 0 {
            return Err(NEAR.into());
        }
        if bars * bar % 64 != 0 {
            return Err("the notes of this session have no tick where such a bar begins".into());
        }
        let ticks = u64::try_from(bars * bar / 64)?;
        let samples = (u128::from(ticks) * tick * 2 + sample) / (sample * 2);
        song.start -= u64::try_from(samples)?.min(song.start);
        let heard = self.lasting(&(0..0))?;
        widen(&mut song, 0, ticks, true)?;
        self.slide_ticks(0..0, by(0, ticks), true, true)?;
        self.put_song(song)?;
        self.sounds(&heard)
    }
    /// Give the bar with one number another, and all others along with it.
    /// Nothing moves.
    pub fn renumber_bars(&mut self, from: i64, to: i64) -> Result<()> {
        self.staged(|doc| {
            let mut song = doc.gathered();
            let by = to.checked_sub(from).ok_or(FAR)?;
            song.number = song.number.checked_add(by).ok_or(FAR)?;
            doc.put_song(song)
        })
    }
    /// The number of the first bar.
    pub fn first_bar(&self) -> i64 {
        self.song.as_ref().map_or(1, |s| s.number)
    }
}
const NEAR: &str = "on its own the song start moves by whole bars. \
                    Choose a place closer to another bar";
