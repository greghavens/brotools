//! Notes picked by what they are, and moved to tracks of their own. Ticks are
//! those of the counter, of which a quarter note has 960.
use super::*;
use midi::{Event, Score};
use performance::Notes;
use song::meters;
use std::{collections::BTreeSet, sync::Arc};

/// Notes that begin this close to the first one are a chord with it.
const CHORD: u64 = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pick {
    #[default]
    All,
    Between(u8, u8),
    /// So many of the highest or lowest notes of each chord.
    Top(u8),
    Bottom(u8),
}
/// Each range holds both of its ends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Criteria {
    pub pick: Pick,
    pub velocity: Option<(u8, u8)>,
    pub duration: Option<(u64, u64)>,
    /// Beat and tick inside the bar.
    pub position: Option<((u64, u64), (u64, u64))>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Split {
    /// Take the notes out of their track.
    pub cut: bool,
    /// A new track for each pitch.
    pub pitches: bool,
    /// Take along all controllers of the track.
    pub controllers: bool,
}

/// What sets the sound goes along with notes: programs and their banks.
fn sound(e: &Event) -> bool {
    e.meta.is_none()
        && (e.status >> 4 == 0xc || e.status >> 4 == 0xb && matches!(e.data[0], 0 | 32))
}
fn key_name(key: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let name = NAMES[usize::from(key % 12)];
    format!("{name}{}", i16::from(key / 12) - 2)
}
fn ordered<T: PartialOrd>(range: &Option<(T, T)>) -> bool {
    range.as_ref().is_none_or(|(low, high)| low <= high)
}

impl Session {
    /// Those of the notes that meet all criteria.
    pub fn pick_notes(&self, notes: &Notes, by: &Criteria) -> Result<Notes> {
        let pitches = !matches!(by.pick, Pick::Between(low, high) if low > high);
        let ranges = ordered(&by.velocity) && ordered(&by.duration) && ordered(&by.position);
        if !pitches || !ranges {
            return Err("the lowest value of a range is above the highest".into());
        }
        if matches!(by.pick, Pick::Top(0) | Pick::Bottom(0)) {
            return Err("choose one or more notes of each chord".into());
        }
        let score = Score::compile(self)?;
        let song = self.gathered();
        let bars = meters(&song);
        let ppq = u64::from(song.ppq);
        let counted =
            |ticks: u64| (u128::from(ticks) * 960 + u128::from(ppq) / 2) / u128::from(ppq);
        let place = |tick: u64| {
            let own = bars.range(..=tick).next_back();
            let (at, meter) = own.map_or((0, song::Meter::default()), |m| (*m.0, *m.1));
            let into = u128::from(tick - at) * 64 % u128::from(meter.bar(song.ppq));
            let beat = u128::from(meter.beat(song.ppq));
            let ticks = into % beat * 960 / (64 * u128::from(ppq));
            ((into / beat + 1) as u64, ticks as u64)
        };
        let mut out = Notes::new();
        for (track, all) in self.by_track(&score, notes)? {
            let events = &self.tracks[track].midi.as_ref().ok_or(GONE)?.events;
            let mut all = all
                .into_iter()
                .map(|n| (events[n.on].tick, n))
                .collect::<Vec<_>>();
            all.sort_by_key(|(tick, n)| (*tick, n.on));
            let chord = |from: u64, tick: u64| {
                u128::from(tick - from) * 960 <= u128::from(CHORD) * u128::from(ppq)
            };
            let mut picked = Vec::new();
            let mut rest = &all[..];
            while let Some((from, _)) = rest.first() {
                let count = rest.partition_point(|(tick, _)| chord(*from, *tick));
                let (own, more) = rest.split_at(count);
                rest = more;
                let mut own = own.to_vec();
                match by.pick {
                    Pick::All => {}
                    Pick::Between(low, high) => own.retain(|(_, n)| (low..=high).contains(&n.key)),
                    Pick::Top(n) => {
                        own.sort_by_key(|(_, n)| std::cmp::Reverse(n.key));
                        own.truncate(n.into());
                    }
                    Pick::Bottom(n) => {
                        own.sort_by_key(|(_, n)| n.key);
                        own.truncate(n.into());
                    }
                }
                picked.extend(own);
            }
            picked.retain(|(tick, n)| {
                let long = n.off.map_or(0, |off| events[off].tick - tick);
                let within = |(low, high): (u64, u64)| {
                    (u128::from(low)..=u128::from(high)).contains(&counted(long))
                };
                by.velocity
                    .is_none_or(|(low, high)| (low..=high).contains(&n.velocity))
                    && by.duration.is_none_or(within)
                    && by
                        .position
                        .is_none_or(|(low, high)| (low..=high).contains(&place(*tick)))
            });
            out.extend(picked.into_iter().map(|(_, n)| (track, n.on)));
        }
        Ok(out)
    }
    /// Put notes on new tracks behind their own, which are copies of it with
    /// nothing else to play. Returns the new tracks.
    pub fn split_notes(&mut self, notes: &Notes, how: &Split) -> Result<BTreeSet<usize>> {
        if notes.is_empty() {
            return Err("no notes to split".into());
        }
        let score = Score::compile(self)?;
        let all = self.by_track(&score, notes)?;
        self.staged(|doc| {
            let mut made = BTreeSet::new();
            // From the last track on, so that the others keep their numbers.
            for (track, all) in all.into_iter().rev() {
                doc.tracks[track].thawed()?;
                let name = doc.tracks[track].name.clone();
                let midi = doc.tracks[track].midi.as_ref().ok_or(GONE)?;
                let old = midi.events.clone();
                let mut parts = BTreeMap::<Option<u8>, BTreeSet<usize>>::new();
                for n in &all {
                    let part = parts.entry(how.pitches.then_some(n.key)).or_default();
                    part.extend([Some(n.on), n.off].into_iter().flatten());
                }
                // The copies get their own notes below. All of them at once could
                // be more than a session can play.
                let score = &score.notes[track];
                let played = score.iter().flat_map(|n| [Some(n.on), n.off]);
                let played = played.flatten().collect::<BTreeSet<_>>();
                let bare = old.iter().enumerate();
                let bare = bare.filter(|(n, _)| !played.contains(n));
                let bare = bare.map(|(_, e)| e.clone()).collect();
                doc.tracks[track].midi.as_mut().ok_or(GONE)?.events = Arc::new(bare);
                let like = Duplicate {
                    copies: parts.len(),
                    alternates: false,
                    after_last: false,
                    ..Default::default()
                };
                let new = doc.duplicate_tracks(&BTreeSet::from([track]), &like)?;
                if new.len() != parts.len() || new.first() <= Some(&track) {
                    return Err(format!("{name} cannot be split").into());
                }
                let mut names = doc.names();
                for (&i, (key, own)) in new.iter().zip(&parts) {
                    let last = old.len() - 1;
                    let stays = |(n, e): &(usize, &Event)| {
                        let other = !played.contains(n) && !tracks::conducts(e);
                        // An end that belongs to no note stays where it is.
                        let note = e.meta.is_none() && matches!(e.status >> 4, 8 | 9);
                        let plain = e.meta.is_some() || how.controllers && !note || sound(e);
                        *n == last || own.contains(n) || other && plain
                    };
                    let events = old.iter().enumerate().filter(stays);
                    let events = events.map(|(_, e)| e.clone()).collect();
                    let copy = &mut doc.tracks[i];
                    copy.midi.as_mut().ok_or(GONE)?.events = Arc::new(events);
                    if let Some(key) = key {
                        names.remove(&copy.name);
                        copy.name =
                            tracks::free_name(&format!("{name} {}", key_name(*key)), &mut names);
                    }
                }
                let mut left = old;
                if how.cut {
                    let gone = parts.into_values().flatten().collect::<BTreeSet<_>>();
                    let events = left.iter().enumerate().filter(|(n, _)| !gone.contains(n));
                    left = Arc::new(events.map(|(_, e)| e.clone()).collect());
                }
                doc.tracks[track].midi.as_mut().ok_or(GONE)?.events = left;
                let count = new.len();
                made = made.into_iter().map(|i| i + count).chain(new).collect();
            }
            doc.check_mix()?;
            Ok(made)
        })
    }
    fn by_track(&self, score: &Score, notes: &Notes) -> Result<BTreeMap<usize, Vec<midi::Note>>> {
        let mut out = BTreeMap::<usize, Vec<_>>::new();
        for &(track, _) in notes {
            out.entry(track).or_default();
        }
        for (&track, own) in &mut out {
            let all = score.notes.get(track).ok_or(GONE)?.iter();
            own.extend(
                all.filter(|n| n.off.is_some() && notes.contains(&(track, n.on)))
                    .cloned(),
            );
        }
        match out.values().map(Vec::len).sum::<usize>() == notes.len() {
            true => Ok(out),
            false => Err(GONE.into()),
        }
    }
}
const GONE: &str = "a note is not there any more. Select the notes again";
