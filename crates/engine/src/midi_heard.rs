//! What keyboards play while a take runs, and the passes over the timeline that
//! it is cut into.
use super::*;
use midi_take::{Round, Struck};
use std::{
    collections::{BTreeMap, VecDeque},
    ops::Range,
    sync::Arc,
    time::Instant,
};

/// Messages one take can hold. No hand plays more in a day.
const MOST: usize = 4_000_000;

/// A message of one channel, when it was played on the clock of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub port: Arc<str>,
    pub at: Instant,
    pub bytes: [u8; 3],
}
/// What a track takes: from every keyboard and channel, or from one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listen {
    pub port: Option<String>,
    /// 0 to 15.
    pub channel: Option<u8>,
}
impl Listen {
    pub fn takes(&self, played: &Played) -> bool {
        let port = self.port.as_deref().is_none_or(|p| p == &*played.port);
        port && self.channel.is_none_or(|c| c == played.bytes[0] & 15)
    }
}
/// A part of the timeline that is recorded in one go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pass {
    /// Where it starts, as the clock of the take counts.
    pub from: i64,
    pub range: Range<u64>,
}
impl Pass {
    fn end(&self) -> i64 {
        let long = self.range.end.saturating_sub(self.range.start);
        self.from.saturating_add_unsigned(long)
    }
}

/// A key, or something else that stays where it is put.
type Kind = (u8, u8);
/// What a message sets, and whether it lets go of a key.
fn holds([status, first, second]: [u8; 3]) -> Option<(Kind, bool)> {
    let channel = status & 15;
    match status >> 4 {
        9 if second > 0 => Some(((0x90 | channel, first), false)),
        8 | 9 => Some(((0x90 | channel, first), true)),
        0xb if matches!(first, 1 | 64..=69) => Some(((status, first), false)),
        0xd | 0xe => Some(((status, 0), false)),
        _ => None,
    }
}

/// Listens all the time, because a key can be down before a take begins.
#[derive(Default)]
pub struct Ears {
    held: BTreeMap<(Arc<str>, Kind), Played>,
    take: Option<Vec<Played>>,
    full: bool,
}
impl Ears {
    /// Each keyboard's messages in the order they were played.
    pub fn hear(&mut self, played: impl IntoIterator<Item = Played>) {
        for one in played {
            match holds(one.bytes) {
                Some((kind, true)) => {
                    self.held.remove(&(one.port.clone(), kind));
                }
                Some((kind, false)) => {
                    self.held.insert((one.port.clone(), kind), one.clone());
                }
                None => {}
            }
            if let Some(take) = &mut self.take {
                self.full |= take.len() >= MOST;
                if !self.full {
                    take.push(one);
                }
            }
        }
    }
    /// A take begins with what is held now.
    pub fn begin(&mut self) {
        self.full = false;
        self.take = Some(self.held.values().cloned().collect());
    }
    /// All that was played since then, in order. Refused if not all of it could
    /// be kept, along with what could.
    pub fn finish(&mut self) -> std::result::Result<Vec<Played>, Vec<Played>> {
        let mut take = self.take.take().unwrap_or_default();
        take.sort_by_key(|p| p.at);
        match self.full {
            true => Err(take),
            false => Ok(take),
        }
    }
}

/// Cut what was played into passes, for `Session::record_midi`. `clock` tells
/// where the take was when something was played, below zero ahead of it. None if
/// it cannot tell.
///
/// A key that is down where a pass starts begins there. Where one pass follows
/// another without a break, as in a loop, it does not begin once more.
pub fn passes(
    take: &[Played],
    from: &Listen,
    passes: &[Pass],
    clock: impl Fn(Instant) -> Option<i64>,
) -> Option<Vec<Round>> {
    let all = take.iter().filter(|p| from.takes(p));
    let all = all.map(|p| Some((clock(p.at)?, p.bytes)));
    let mut all = all.collect::<Option<VecDeque<_>>>()?;
    all.make_contiguous().sort_by_key(|p| p.0);
    let mut held = BTreeMap::new();
    let mut count = 0;
    let mut follow = |at, bytes, held: &mut BTreeMap<Kind, (usize, i64, [u8; 3])>| {
        count += 1;
        match holds(bytes) {
            Some((kind, true)) => {
                held.remove(&kind);
            }
            Some((kind, false)) => {
                held.insert(kind, (count, at, bytes));
            }
            None => {}
        }
    };
    let mut rounds = Vec::with_capacity(passes.len());
    let mut last = None;
    for pass in passes {
        let place = |at: i64| {
            let past = at.saturating_sub(pass.from);
            past.saturating_add_unsigned(pass.range.start)
        };
        while let Some((at, bytes)) = all.pop_front_if(|p| p.0 < pass.from) {
            follow(at, bytes, &mut held);
        }
        let mut played = Vec::new();
        if last != Some(pass.from) {
            let mut early = held.values().copied().collect::<Vec<_>>();
            early.sort();
            played.extend(early.into_iter().map(|(_, at, bytes)| Struck {
                frame: place(at),
                bytes,
            }));
        }
        while let Some((at, bytes)) = all.pop_front_if(|p| p.0 < pass.end()) {
            follow(at, bytes, &mut held);
            played.push(Struck {
                frame: place(at),
                bytes,
            });
        }
        last = Some(pass.end());
        rounds.push(Round {
            range: pass.range.clone(),
            played,
        });
    }
    Some(rounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_take_that_is_too_long_says_so() {
        let one = Played {
            port: "A".into(),
            at: Instant::now(),
            bytes: [0x90, 60, 1],
        };
        let mut ears = Ears::default();
        ears.begin();
        ears.take = Some(vec![one.clone(); MOST - 1]);
        ears.hear([one.clone()]);
        assert!(!ears.full);
        ears.hear([one]);
        assert_eq!(ears.finish().unwrap_err().len(), MOST);
        ears.begin();
        assert_eq!(ears.finish().unwrap().len(), 1);
    }
}
