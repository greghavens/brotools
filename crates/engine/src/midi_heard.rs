//! What keyboards play while a take runs, and the passes over the timeline that
//! it is cut into.
use super::*;
use midi_take::{Round, Struck};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
    sync::Arc,
    time::Instant,
};

/// Messages one take can hold. No hand plays more in a day.
const MOST: usize = 4_000_000;
const TOO_MANY: &str = "Too many keys are held in too many passes";

/// A message of one channel, when it was played on the clock of this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Played {
    pub port: Arc<str>,
    pub at: Instant,
    pub bytes: [u8; 3],
}
/// What a track takes: from every keyboard and channel, or from one.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Listen {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<String>,
    /// 0 to 15.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<u8>,
}
impl Listen {
    pub fn is_all(&self) -> bool {
        *self == Self::default()
    }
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
    fn end(&self) -> i128 {
        let long = self.range.end.saturating_sub(self.range.start);
        i128::from(self.from) + i128::from(long)
    }
    /// Where on the timeline something is that the take has here.
    fn place(&self, at: i64) -> Result<i64> {
        let past = i128::from(at) - i128::from(self.from);
        let place = i64::try_from(past + i128::from(self.range.start));
        Ok(place.map_err(|_| "The recording lies outside the longest session")?)
    }
}

/// A key, its pressure, or something else that stays where it is put.
type Kind = (u8, u8);
/// Where it goes when it is let go.
fn rest((status, number): Kind) -> [u8; 3] {
    match status >> 4 {
        0xe => [status, 0, 64],
        0xb if number == 11 => [status, 11, 127],
        _ => [status, number, 0],
    }
}
struct Down<T> {
    port: Arc<str>,
    /// Counts up, as two can come at the same time.
    count: u64,
    at: T,
    bytes: [u8; 3],
}
/// What is down on every keyboard. A key goes up once no keyboard holds it.
struct Hands<T> {
    down: BTreeMap<Kind, Vec<Down<T>>>,
    count: u64,
    /// Keys whose strike the pass has, and which keyboard struck last.
    sounds: BTreeMap<Kind, Arc<str>>,
    /// Channels and keyboards with notes that only the pedal still holds.
    ring: BTreeSet<(u8, Arc<str>)>,
}
impl<T> Default for Hands<T> {
    fn default() -> Self {
        Self {
            down: BTreeMap::new(),
            count: 0,
            sounds: BTreeMap::new(),
            ring: BTreeSet::new(),
        }
    }
}
impl<T: Copy> Hands<T> {
    fn has(&self, kind: Kind, port: &str) -> bool {
        let all = self.down.get(&kind);
        all.is_some_and(|all| all.iter().any(|d| *d.port == *port))
    }
    fn lift(&mut self, kind: Kind, port: &str) {
        if let Some(all) = self.down.get_mut(&kind) {
            all.retain(|d| *d.port != *port);
            if all.is_empty() {
                self.down.remove(&kind);
            }
        }
    }
    fn put(&mut self, kind: Kind, port: &Arc<str>, at: T, bytes: [u8; 3]) {
        self.lift(kind, port);
        self.count += 1;
        self.down.entry(kind).or_default().push(Down {
            port: port.clone(),
            count: self.count,
            at,
            bytes,
        });
    }
    /// What this keyboard has down of one status.
    fn own(&self, status: u8, port: &str) -> Vec<(u64, Kind, [u8; 3])> {
        let all = self.down.range((status, 0)..=(status, 127));
        let all = all.flat_map(|(kind, all)| all.iter().map(move |d| (kind, d)));
        let all = all.filter(|(_, d)| *d.port == *port);
        all.map(|(kind, d)| (d.count, *kind, d.bytes)).collect()
    }
    /// What counts: the last of all keyboards.
    fn now(&self, kind: Kind) -> [u8; 3] {
        let last = self.down.get(&kind).and_then(|all| all.last());
        last.map_or(rest(kind), |d| d.bytes)
    }
    fn sustains(&self, channel: u8) -> bool {
        self.now((0xb0 | channel, 64))[2] >= 64
    }
    /// What another keyboard still does counts again.
    fn give_back(&mut self, kind: Kind, port: &str, say: &mut impl FnMut([u8; 3])) {
        let was = self.now(kind);
        self.lift(kind, port);
        let now = self.now(kind);
        if now != was {
            say(now);
        }
    }
    /// The note of this key ends, or rings on by the pedal. It is that of who
    /// struck it and of all that hold it.
    fn stop(&mut self, key: Kind) {
        let channel = key.0 & 15;
        if let Some(port) = self.sounds.remove(&key)
            && self.sustains(channel)
        {
            let held = self.down.get(&key).into_iter().flatten();
            let ports = held.map(|d| d.port.clone()).chain([port]);
            self.ring.extend(ports.map(|port| (channel, port)));
        }
    }
    /// A pass begins, with a strike of all that is held or without.
    fn begin(&mut self, struck: bool) {
        self.ring.clear();
        self.sounds.clear();
        if struck {
            let keys = self.down.iter().filter(|x| x.0.0 >> 4 == 9);
            let keys = keys.filter_map(|(k, all)| Some((*k, all.last()?.port.clone())));
            self.sounds.extend(keys);
        }
    }
    /// Go on as if the pass began here, without the keys that it has no strike
    /// of. The last strike of each key that is held, and all its pressure.
    fn anew(&mut self) -> Vec<&Down<T>> {
        self.ring.clear();
        for (key, port) in &mut self.sounds {
            if let Some(last) = self.down.get(key).and_then(|all| all.last()) {
                *port = last.port.clone();
            }
        }
        let all = self.sounds.keys().flat_map(|key| {
            let pressure = (0xa0 | key.0 & 15, key.1);
            let last = self.down.get(key).and_then(|all| all.last());
            let last = last.map(|d| (*key, d));
            let all = self.down.get(&pressure).into_iter().flatten();
            last.into_iter().chain(all.map(move |d| (pressure, d)))
        });
        self.sorted(all)
    }
    fn release(&mut self, key: Kind, port: &Arc<str>, off: [u8; 3], say: &mut impl FnMut([u8; 3])) {
        let channel = key.0 & 15;
        let pressure = (0xa0 | channel, key.1);
        let mut all = self.down.get(&key).into_iter().flatten();
        if all.any(|d| *d.port != **port) {
            self.lift(key, port);
            return self.give_back(pressure, port, say);
        }
        self.stop(key);
        self.lift(key, port);
        self.lift(pressure, port);
        say(off);
    }
    /// Follow a message, and say what a track with all keyboards gets of it.
    fn play(&mut self, port: &Arc<str>, at: T, bytes: [u8; 3], mut say: impl FnMut([u8; 3])) {
        let [status, first, second] = bytes;
        let channel = status & 15;
        let (key, pressure) = ((0x90 | channel, first), (0xa0 | channel, first));
        match status >> 4 {
            9 if second > 0 => {
                // It ends the note that this key has.
                self.stop(key);
                self.put(key, port, at, bytes);
                self.sounds.insert(key, port.clone());
                say(bytes);
                let was = self.now(pressure);
                self.lift(pressure, port);
                let now = self.now(pressure);
                // The new note has none yet.
                if self.down[&key].len() > 1 && (was != now || now != rest(pressure)) {
                    say(now);
                }
            }
            8 | 9 => self.release(key, port, bytes, &mut say),
            // It means nothing without the key.
            0xa => {
                if self.has(key, port) {
                    self.put(pressure, port, at, bytes);
                    say(bytes);
                }
            }
            // All controllers of this keyboard go back. The message itself
            // would also move those of the others.
            0xb if first == 121 => {
                for status in [0xa0, 0xb0, 0xd0, 0xe0] {
                    for (_, kind, bytes) in self.own(status | channel, port) {
                        if self.down[&kind].len() > 1 {
                            self.give_back(kind, port, &mut say);
                        } else if bytes != rest(kind) {
                            self.put(kind, port, at, rest(kind));
                            say(rest(kind));
                        }
                    }
                }
            }
            // All keys go up. That is written as their ends, because the
            // message would also cut what others play.
            0xb if matches!(first, 120 | 123..) => {
                let mut all = self.own(0x90 | channel, port);
                all.sort();
                for (_, kind, _) in all {
                    self.release(kind, port, [0x80 | channel, kind.1, 64], &mut say);
                }
                // The sound stops as well, so the pedal goes up for a moment.
                if first == 120 && self.ring.contains(&(channel, port.clone())) {
                    self.ring.retain(|r| r.0 != channel);
                    say([status, 64, 0]);
                    say(self.now((status, 64)));
                }
                if first > 123 {
                    say(bytes);
                }
            }
            0xb if matches!(first, 1 | 11 | 64..=69) => {
                self.put((status, first), port, at, bytes);
                say(bytes);
            }
            0xd | 0xe => {
                self.put((status, 0), port, at, bytes);
                say(bytes);
            }
            _ => say(bytes),
        }
        if !self.ring.is_empty() && !self.sustains(channel) {
            self.ring.retain(|r| r.0 != channel);
        }
    }
    fn len(&self) -> usize {
        self.down.values().map(Vec::len).sum()
    }
    fn all(&self) -> Vec<&Down<T>> {
        let all = self.down.iter();
        self.sorted(all.flat_map(|(kind, all)| all.iter().map(|d| (*kind, d))))
    }
    /// In the order it was played, but pressure behind all strikes of its key.
    fn sorted<'a>(&self, all: impl Iterator<Item = (Kind, &'a Down<T>)>) -> Vec<&'a Down<T>>
    where
        T: 'a,
    {
        let count = |(status, number): Kind, d: &Down<T>| {
            let key = (0x90 | status & 15, number);
            let strike = match status >> 4 {
                0xa => self.down.get(&key).and_then(|all| all.last()),
                _ => None,
            };
            strike.map_or(d.count, |s| s.count.max(d.count))
        };
        let all = all.map(|(kind, d)| (count(kind, d), d));
        let mut all = all.collect::<Vec<_>>();
        all.sort_by_key(|(count, d)| (*count, d.bytes[0] >> 4 == 0xa, d.count));
        all.into_iter().map(|x| x.1).collect()
    }
}

/// Listens all the time, because a key can be down before a take begins.
#[derive(Default)]
pub struct Ears {
    hands: Hands<Instant>,
    take: Option<Vec<Played>>,
    full: bool,
}
impl Ears {
    /// Each keyboard's messages in the order they were played.
    pub fn hear(&mut self, played: impl IntoIterator<Item = Played>) {
        self.hear_if(played, |_| true);
    }
    /// Keep the keyboard state independent of the recording filter.
    pub fn hear_if(
        &mut self,
        played: impl IntoIterator<Item = Played>,
        mut keep: impl FnMut(&Played) -> bool,
    ) {
        for one in played {
            self.hands.play(&one.port, one.at, one.bytes, |_| {});
            if let Some(take) = &mut self.take
                && keep(&one)
            {
                self.full |= take.len() >= MOST;
                if !self.full {
                    take.push(one);
                }
            }
        }
    }
    /// A take begins with what is held now.
    pub fn begin(&mut self) {
        self.begin_if(|_| true);
    }
    /// Filter notes already down at the capture boundary too.
    pub fn begin_if(&mut self, keep: impl FnMut(&Played) -> bool) {
        self.full = false;
        let held = self.hands.all().into_iter().map(|d| Played {
            port: d.port.clone(),
            at: d.at,
            bytes: d.bytes,
        });
        self.take = Some(held.filter(keep).collect());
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

/// How many notes that began in a pass were over by the end of `played`.
fn over(played: &[Struck], start: u64) -> usize {
    let (mut on, mut all) = (BTreeMap::new(), 0);
    for s in played.iter().filter(|s| matches!(s.bytes[0] >> 4, 8 | 9)) {
        let key = (s.bytes[0] & 15, s.bytes[1]);
        let gone = match s.bytes[0] >> 4 == 9 && s.bytes[2] > 0 {
            true => on.insert(key, s.frame),
            false => on.remove(&key),
        };
        all += usize::from(gone.is_some_and(|at| i128::from(at) >= i128::from(start)));
    }
    all
}

/// Cut what was played into passes, for `Session::record_midi`. `clock` tells
/// where the take was when something was played, below zero ahead of it. None if
/// it cannot tell.
///
/// A key that is down where a pass starts begins there. Where one pass follows
/// another without a break, as in a loop, it does not begin once more. Nothing
/// is written ahead of `bar`, where bar 1 is.
pub fn passes(
    take: &[Played],
    from: &Listen,
    passes: &[Pass],
    bar: u64,
    clock: impl Fn(Instant) -> Option<i64>,
) -> Result<Vec<Round>> {
    cut(take, from, passes, bar, clock, MOST)
}
fn cut(
    take: &[Played],
    from: &Listen,
    passes: &[Pass],
    bar: u64,
    clock: impl Fn(Instant) -> Option<i64>,
    most: usize,
) -> Result<Vec<Round>> {
    let mut rounds = Vec::with_capacity(passes.len());
    let all = passes.iter().cloned();
    each(take, from, all, bar, clock, most, |_, round| {
        rounds.push(round)
    })?;
    Ok(rounds)
}
/// The same one by one, as a short loop can go round very often.
pub fn each_pass(
    take: &[Played],
    from: &Listen,
    passes: impl IntoIterator<Item = Pass>,
    bar: u64,
    clock: impl Fn(Instant) -> Option<i64>,
    give: impl FnMut(&Pass, Round),
) -> Result<()> {
    each(take, from, passes, bar, clock, MOST, give)
}
/// `most` limits what is held at the starts of all passes together.
fn each(
    take: &[Played],
    from: &Listen,
    passes: impl IntoIterator<Item = Pass>,
    bar: u64,
    clock: impl Fn(Instant) -> Option<i64>,
    most: usize,
    mut give: impl FnMut(&Pass, Round),
) -> Result<()> {
    let all = take.iter().filter(|p| from.takes(p));
    let all = all.map(|p| Some((clock(p.at)?, p)));
    let all = all.collect::<Option<Vec<_>>>();
    let mut all = all.ok_or("The time of the recorded notes is not known")?;
    all.sort_by_key(|p| p.0);
    let mut all = all.into_iter().peekable();
    let mut hands = Hands::default();
    let (mut last, mut held) = (None, 0);
    // Expression is a volume, and only followed for the sake of resets.
    let expression = |d: &&Down<i64>| d.bytes[0] >> 4 == 0xb && d.bytes[1] == 11;
    for pass in passes {
        while let Some((at, p)) = all.next_if(|p| p.0 < pass.from) {
            hands.play(&p.port, at, p.bytes, |_| {});
        }
        let mut played = Vec::new();
        let follows = last == Some(i128::from(pass.from));
        hands.begin(!follows);
        if !follows {
            held += hands.len();
            if held > most {
                return Err(TOO_MANY.into());
            }
            for d in hands.all().into_iter().filter(|d| !expression(d)) {
                played.push(Struck {
                    frame: pass.place(d.at)?,
                    bytes: d.bytes,
                });
            }
        }
        let mut left_out = 0;
        if (pass.range.start..pass.range.end).contains(&bar) && pass.range.start < bar {
            let ahead = i128::from(pass.from) + i128::from(bar - pass.range.start);
            while let Some((at, p)) = all.next_if(|p| i128::from(p.0) < ahead) {
                let frame = pass.place(at)?;
                let say = |bytes| played.push(Struck { frame, bytes });
                hands.play(&p.port, at, p.bytes, say);
            }
            left_out = over(&played, pass.range.start);
            // Bar 1 finds what is held there, whoever struck it before.
            let before = played.len();
            played.retain(|s| !matches!(s.bytes[0] >> 4, 8..=0xa));
            let anew = hands.anew();
            // Pressure of all keyboards can come again in every pass.
            held += anew.len().saturating_sub(before - played.len());
            if held > most {
                return Err(TOO_MANY.into());
            }
            for d in anew {
                played.push(Struck {
                    frame: pass.place(d.at)?,
                    bytes: d.bytes,
                });
            }
        }
        while let Some((at, p)) = all.next_if(|p| i128::from(p.0) < pass.end()) {
            let frame = pass.place(at)?;
            let say = |bytes| played.push(Struck { frame, bytes });
            hands.play(&p.port, at, p.bytes, say);
        }
        last = Some(pass.end());
        let round = Round {
            range: pass.range.clone(),
            played,
            left_out,
            gone: vec![],
        };
        give(&pass, round);
    }
    Ok(())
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
    #[test]
    fn keys_held_in_very_many_passes_are_refused() {
        let at = Instant::now();
        let port: Arc<str> = "A".into();
        let take = (0..10).map(|key| Played {
            port: port.clone(),
            at,
            bytes: [0x90, key, 1],
        });
        let take = take.collect::<Vec<_>>();
        let all = (1..=10).map(|n| Pass {
            from: n * 100,
            range: 0..50,
        });
        let all = all.collect::<Vec<_>>();
        let cut = |most| cut(&take, &Listen::default(), &all, 0, |_| Some(0), most);
        assert_eq!(cut(100).unwrap().len(), 10);
        assert!(cut(99).is_err());
    }
    #[test]
    fn pressure_that_comes_again_in_every_pass_is_limited() {
        let zero = Instant::now();
        let played = |port: usize, at: u64, bytes| Played {
            port: port.to_string().into(),
            at: zero + std::time::Duration::from_secs(at),
            bytes,
        };
        let mut take = vec![];
        for port in 0..10 {
            take.push(played(port, 0, [0x90, 60, 1]));
            take.push(played(port, 0, [0xa0, 60, 9]));
        }
        // Each pass is ten long, and bar 1 is in its middle.
        let struck = (0..10).map(|n| played(0, 11 + n * 10, [0x90, 60, 2]));
        let all = (0..10).map(|n| Pass {
            from: 10 + n * 10,
            range: 0..10,
        });
        let all = all.collect::<Vec<_>>();
        let cut = |take: &[Played], most| {
            let clock = |at: Instant| Some((at - zero).as_secs() as i64);
            cut(take, &Listen::default(), &all, 5, clock, most)
        };
        // Keys that are only held cost nothing in the passes that follow.
        assert!(cut(&take, 20).is_ok());
        take.extend(struck);
        let rounds = cut(&take, 200).unwrap();
        let all = rounds.iter().map(|r| r.played.len()).sum::<usize>();
        // The strike of each pass is replaced by the one at bar 1.
        assert!((10..=20 + 10 * 10).contains(&all), "{all}");
        assert!(cut(&take, 60).is_err());
    }
    #[test]
    fn the_last_frame_of_the_clock_counts() {
        let played = Played {
            port: "A".into(),
            at: Instant::now(),
            bytes: [0x90, 60, 1],
        };
        let all = |start| Pass {
            from: i64::MAX - 1,
            range: start..start + 2,
        };
        let cut = |start| {
            let clock = |_| Some(i64::MAX);
            passes(
                std::slice::from_ref(&played),
                &Listen::default(),
                &[all(start)],
                0,
                clock,
            )
        };
        assert_eq!(cut(0).unwrap()[0].played[0].frame, 1);
        assert!(cut(i64::MAX as u64).is_err());
    }
}
