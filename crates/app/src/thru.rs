//! What keyboards play, on its way to the tracks that are heard live. It goes
//! from the thread of each keyboard straight to the output's callback, so it
//! waits neither for the window nor for a take.
//!
//! The queue has a fixed size. If it is ever full, what did not fit is not
//! merely left out, as it could be the end of a note: the callback is told by a
//! counter, which cannot be full, and lets go of everything. Whatever else makes
//! a track let go is counted as well, so it never waits for what is queued.
use super::*;
use brotools_engine::{
    Cuts, Strips,
    midi_heard::{Listen, Played},
};
use rtrb::{Consumer, Producer, RingBuffer};
use std::collections::BTreeSet;
use std::sync::{
    Mutex, PoisonError,
    atomic::Ordering::{Acquire, Release},
};

/// Messages that may wait. One counts once for each track that hears it.
const ROOM: usize = 8192;
/// Most of them that one block takes. The others follow with the next.
const BLOCK: usize = 512;
/// Notes that messages may be work for in each frame of a block. The timeline
/// has as many at most.
const WORK: usize = 16;

#[derive(Clone, Copy)]
struct Item {
    /// The strips that the track is one of. See `Out::set`.
    set: u64,
    track: usize,
    /// How often the track had let go of everything by then.
    cut: u64,
    port: u16,
    /// The message, or none if the keyboard lets go of all it holds.
    bytes: Option<[u8; 3]>,
}
#[derive(Default)]
struct Shared {
    /// Counts what did not fit.
    lost: AtomicU64,
    /// Where the timeline stands while nothing plays.
    at: AtomicU64,
}
/// The strips that tracks are played through: which they are, their counters,
/// and which tracks went on from what other strips.
pub struct Through {
    pub set: u64,
    pub cuts: Cuts,
    pub kept: (u64, BTreeSet<usize>),
}
/// The way to one open output.
pub struct Wire {
    queue: Producer<Item>,
    shared: Arc<Shared>,
}
#[derive(Default)]
struct Desk {
    wire: Option<Wire>,
    /// Every keyboard heard so far. Its place stands for it in the callback.
    ports: Vec<Arc<str>>,
    set: u64,
    cuts: Cuts,
    tracks: Vec<(usize, Listen)>,
}
impl Desk {
    fn send(&mut self, track: usize, port: u16, bytes: Option<[u8; 3]>) {
        let Some(wire) = &mut self.wire else { return };
        let item = Item {
            set: self.set,
            track,
            cut: self.cuts.get(track).map_or(0, |c| c.load(Relaxed)),
            port,
            bytes,
        };
        if wire.queue.push(item).is_err() {
            wire.shared.lost.fetch_add(1, Release);
        }
    }
    /// The tracks that are not to go `on` let go of everything.
    fn cut(&self, on: impl Fn(&(usize, Listen)) -> bool) {
        for track in self.tracks.iter().filter(|t| !on(t)) {
            if let Some(cut) = self.cuts.get(track.0) {
                cut.fetch_add(1, Release);
            }
        }
    }
}
/// The end that keyboards and the window share. No callback of a device ever
/// takes this lock.
#[derive(Clone, Default)]
pub struct Thru(Arc<Mutex<Desk>>);
impl Thru {
    fn desk(&self) -> std::sync::MutexGuard<'_, Desk> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// A message from this keyboard, or nothing more until it plays again.
    pub fn play(&self, port: &Arc<str>, bytes: Option<[u8; 3]>) {
        let mut desk = self.desk();
        if desk.wire.is_none() {
            return;
        }
        let known = desk.ports.iter().position(|p| p == port);
        let n = known.unwrap_or_else(|| {
            desk.ports.push(port.clone());
            desk.ports.len() - 1
        });
        let n = n as u16;
        let Some(bytes) = bytes else {
            // One for each track, as each can have many notes to end.
            for i in 0..desk.tracks.len() {
                let track = desk.tracks[i].0;
                desk.send(track, n, None);
            }
            return;
        };
        // The same choice as a take makes.
        let played = Played {
            port: port.clone(),
            at: Instant::now(),
            bytes,
        };
        for i in 0..desk.tracks.len() {
            let (track, listen) = &desk.tracks[i];
            if listen.takes(&played) {
                let track = *track;
                desk.send(track, n, Some(bytes));
            }
        }
    }
    /// An output has opened.
    pub fn connect(&self, wire: Option<Wire>) {
        let mut desk = self.desk();
        (desk.wire, desk.set) = (wire, 0);
        desk.cuts = Default::default();
        desk.tracks.clear();
    }
    /// These tracks hear these keyboards from now on, through these strips. One
    /// that no longer does, or hears another, lets go of what it holds.
    pub fn turn(&self, strips: Option<Through>, tracks: Vec<(usize, Listen)>, at: u64) {
        let mut desk = self.desk();
        if let Some(wire) = &desk.wire {
            wire.shared.at.store(at, Relaxed);
        }
        let (set, cuts, (last, kept)) =
            strips.map_or_else(Default::default, |s| (s.set, s.cuts, s.kept));
        // Those before may go on for a while, and new ones begin with nothing,
        // unless they went on with what was held.
        let same = |t: usize| desk.set == set || desk.set == last && kept.contains(&t);
        desk.cut(|t| same(t.0) && tracks.contains(t));
        (desk.set, desk.cuts, desk.tracks) = (set, cuts, tracks);
    }
    /// Lets go of everything.
    pub fn hush(&self) {
        self.desk().cut(|_| false);
    }
}
/// The callback's end. It never waits, and takes and frees no memory.
pub struct Hands {
    queue: Consumer<Item>,
    shared: Arc<Shared>,
    lost: u64,
}
pub fn wire() -> (Wire, Hands) {
    let (to, from) = RingBuffer::new(ROOM);
    let shared = Arc::<Shared>::default();
    let hands = Hands {
        queue: from,
        shared: shared.clone(),
        lost: 0,
    };
    (Wire { queue: to, shared }, hands)
}
impl Hands {
    /// Plays what has come for these strips, ahead of a block of so many
    /// frames. `at` is where playback stands. The `next` strips go on from these
    /// as soon as they can.
    pub fn play(
        &mut self,
        set: u64,
        strips: &mut Strips,
        next: Option<(u64, &Strips)>,
        at: Option<u64>,
        frames: usize,
    ) {
        strips.now = at.unwrap_or_else(|| self.shared.at.load(Relaxed));
        let lost = self.shared.lost.load(Acquire);
        strips.cut();
        if lost != self.lost {
            self.lost = lost;
            // All that came before the loss is among these.
            for _ in 0..ROOM {
                if self.queue.pop().is_err() {
                    break;
                }
            }
            return strips.hush(|_| false);
        }
        let (mut most, mut work) = (BLOCK, frames * WORK);
        for _ in 0..ROOM {
            // What is for later strips waits until they are here, unless it is
            // heard through these in the same way.
            let early = |i: &Item| next.is_some_and(|n| n.0 == i.set && n.1.goes_on(i.track));
            let ready = self.queue.peek().is_ok_and(|i| i.set <= set || early(i));
            if !ready || most == 0 || work == 0 {
                break;
            }
            let Ok(item) = self.queue.pop() else { break };
            // What is over costs nothing. A track that went on takes what was
            // for the strips before, as long as it was not cut since.
            let heeded = strips.heeds(item.track, item.set, set);
            if !heeded || !strips.reaches(item.track, item.cut) {
                continue;
            }
            most -= 1;
            work = work.saturating_sub(match item.bytes {
                Some(bytes) => strips.play(item.track, item.port, bytes),
                None => strips.leave(item.track, item.port),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use brotools_engine::{
        MediaPool, Track, midi,
        plugins::{Insert, spec},
    };

    /// An organ behind three effects that each make eight notes of one.
    fn strips(count: usize) -> Result<Strips> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("mix.json");
        let mut stack = Insert::new("notestack");
        for p in spec("notestack").unwrap().params {
            let n =
                p.id.strip_prefix("note_")
                    .and_then(|n| n.parse::<u8>().ok());
            if n.is_some_and(|n| n <= 8) {
                stack.set(p, 1.);
            }
        }
        let mut keys = Track::auxiliary("Keys".into());
        keys.routing.auxiliary = false;
        keys.midi = Some(midi::MidiTrack::empty(480, "Keys"));
        keys.inserts = vec![stack.clone(), stack.clone(), stack, Insert::new("organ")];
        let mut doc = desktop::blank();
        for n in 0..count {
            keys.name = format!("Keys {n}");
            doc.tracks.push(keys.clone());
        }
        let heard = (0..count).collect();
        let bare = doc.stripped(&heard).0;
        bare.live_strips(&path, &mut MediaPool::default(), &heard, 64)
    }
    fn desk(strips: &Strips) -> (Thru, Hands, Arc<str>) {
        let (wire, hands) = wire();
        let thru = Thru::default();
        thru.connect(Some(wire));
        let all = (0..strips.count()).map(|t| (t, Listen::default()));
        thru.turn(through(strips.cuts()), all.collect(), 0);
        (thru, hands, "Keys".into())
    }
    fn through(cuts: Cuts) -> Option<Through> {
        let kept = Default::default();
        Some(Through { set: 0, cuts, kept })
    }
    const DOWN: Option<[u8; 3]> = Some([0x90, 60, 100]);
    #[test]
    fn a_keyboard_that_goes_takes_no_more_work_than_there_is_time_for() -> Result<()> {
        for hushed in [false, true] {
            let mut strips = strips(32)?;
            let (thru, mut hands, port) = desk(&strips);
            thru.play(&port, DOWN);
            while hands.queue.slots() > 0 {
                hands.play(0, &mut strips, None, None, 64);
            }
            thru.play(&port, None);
            // It is back at once, and this note is not part of what it left.
            thru.play(&port, Some([0x90, 62, 100]));
            hands.play(0, &mut strips, None, None, 64);
            let left = hands.queue.slots();
            assert!((62..64).contains(&left), "{left}");
            if hushed {
                thru.hush();
                hands.play(0, &mut strips, None, None, 64);
                assert_eq!(hands.queue.slots(), 0);
            }
            let mut blocks = 0;
            while hands.queue.slots() > 0 {
                let before = hands.queue.slots();
                hands.play(0, &mut strips, None, None, 64);
                assert!((1..=2).contains(&(before - hands.queue.slots())));
                blocks += 1;
            }
            assert!(hushed || blocks >= 31);
            for t in 0..32 {
                assert_eq!(strips.play(t, 0, [0x80, 60, 0]), 0);
                assert_eq!(strips.play(t, 0, [0x80, 62, 0]) > 0, !hushed);
            }
        }
        Ok(())
    }
    #[test]
    fn a_track_that_hears_another_keyboard_does_not_wait_for_the_queue() -> Result<()> {
        let mut strips = strips(2)?;
        let (thru, mut hands, _) = desk(&strips);
        let ports: [Arc<str>; 2] = ["Upper".into(), "Lower".into()];
        let cuts = strips.cuts();
        let turn = |first: usize| {
            let listens = [first, 1].map(|n| Listen {
                port: Some(ports[n].to_string()),
                channel: None,
            });
            let tracks = listens.into_iter().enumerate().collect();
            thru.turn(through(cuts.clone()), tracks, 0);
        };
        turn(0);
        thru.play(&ports[0], DOWN);
        thru.play(&ports[1], DOWN);
        for _ in 0..4 {
            hands.play(0, &mut strips, None, None, 64);
        }
        assert_eq!(hands.queue.slots(), 0);
        for _ in 0..500 {
            thru.play(&ports[0], Some([0x90, 64, 100]));
            thru.play(&ports[0], Some([0x80, 64, 0]));
        }
        turn(1);
        // Both tracks hear this one now.
        thru.play(&ports[1], Some([0x90, 62, 100]));
        hands.play(0, &mut strips, None, None, 64);
        assert_eq!(strips.play(0, 0, [0x80, 60, 0]), 0);
        hands.play(0, &mut strips, None, None, 64);
        assert_eq!(hands.queue.slots(), 0);
        for (track, key, held) in [(0, 62, true), (1, 60, true), (0, 64, false)] {
            let end = strips.play(track, 1, [0x80, key, 0]);
            assert_eq!(end > 0, held, "{track} {key}");
        }
        Ok(())
    }
    #[test]
    fn a_track_that_was_replaced_hears_nothing_from_before() -> Result<()> {
        let old = strips(3)?;
        let (thru, mut hands, port) = desk(&old);
        // One goes on, and one goes on for the second time.
        let mut next = strips(3)?;
        assert_eq!(next.keep(&[0, 1].into(), &old.handle(), 0).len(), 2);
        let mut last = strips(3)?;
        assert_eq!(last.keep(&[0, 2].into(), &next.handle(), 1).len(), 2);
        // The output has these by now, but the window has told nobody yet.
        thru.play(&port, DOWN);
        while hands.queue.slots() > 0 {
            hands.play(2, &mut last, None, None, 64);
        }
        for (track, held) in [(0, true), (1, false), (2, false)] {
            assert_eq!(last.play(track, 0, [0x80, 60, 0]) > 0, held, "{track}");
        }
        Ok(())
    }
    #[test]
    fn a_block_takes_no_more_work_than_it_has_time_for() -> Result<()> {
        let mut strips = strips(1)?;
        let (thru, mut hands, port) = desk(&strips);
        assert!(strips.play(0, 0, [0x90, 60, 100]) >= 512);
        assert!(strips.play(0, 0, [0x80, 60, 0]) >= 512);
        for _ in 0..256 {
            thru.play(&port, Some([0x90, 60, 100]));
            thru.play(&port, Some([0x80, 60, 0]));
        }
        let mut left = hands.queue.slots();
        assert_eq!(left, 512);
        let mut blocks = 0;
        while left > 0 {
            hands.play(0, &mut strips, None, None, 64);
            let now = hands.queue.slots();
            // At least one, and at most two of 512 notes and more.
            assert!((1..=2).contains(&(left - now)), "{left} {now}");
            (left, blocks) = (now, blocks + 1);
        }
        assert!(blocks >= 256);
        // Plain messages are taken as fast as ever.
        for n in 0..512u32 {
            thru.play(&port, Some([0xb0, 1, (n % 128) as u8]));
        }
        hands.play(0, &mut strips, None, None, 64);
        assert_eq!(hands.queue.slots(), 0);
        Ok(())
    }
    #[test]
    fn a_stop_does_not_wait_for_what_is_queued() -> Result<()> {
        for lost in [false, true] {
            let mut strips = strips(1)?;
            let (thru, mut hands, port) = desk(&strips);
            for round in 0..3 {
                for _ in 0..if lost { ROOM } else { 1000 } {
                    thru.play(&port, Some([0x90, 60, 100]));
                }
                thru.hush();
                if !lost {
                    // What comes behind it is played.
                    thru.play(&port, Some([0x90, 62, 100]));
                }
                hands.play(0, &mut strips, None, None, 64);
                assert_eq!(hands.queue.slots(), 0, "{lost} {round}");
                // The note behind it has the only end there is.
                assert_eq!(strips.play(0, 0, [0x80, 60, 0]), 0);
                let end = strips.play(0, 0, [0x80, 62, 0]);
                assert_eq!(end > 0, !lost, "{lost} {round}");
            }
            // A message can bring the news of a cut ahead of its counter.
            assert!(strips.play(0, 0, [0x90, 64, 100]) > 0);
            assert!(strips.reaches(0, 4) && !strips.reaches(0, 3));
            assert_eq!(strips.play(0, 0, [0x80, 64, 0]), 0);
        }
        Ok(())
    }
}
