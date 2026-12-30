//! What keyboards play, on its way to the tracks that are heard live. It goes
//! from the thread of each keyboard straight to the output's callback, so it
//! waits neither for the window nor for a take.
//!
//! The queue has a fixed size. If it is ever full, what did not fit is not
//! merely left out, as it could be the end of a note: the callback is told by a
//! counter, which cannot be full, and lets go of everything.
use super::*;
use brotools_engine::{
    Strips,
    midi_heard::{Listen, Played},
};
use rtrb::{Consumer, Producer, RingBuffer};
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
enum Act {
    /// A message for one track.
    Play(usize, [u8; 3]),
    /// The keyboard lets go of all it holds.
    Leave,
    /// One track, or all of them, let go of everything.
    Hush(Option<usize>),
}
#[derive(Clone, Copy)]
struct Item {
    /// The strips that the track is one of. See `Out::set`.
    set: u64,
    port: u16,
    act: Act,
}
#[derive(Default)]
struct Shared {
    /// Counts what did not fit.
    lost: AtomicU64,
    /// Counts how often everything was let go, each time once that is queued.
    hushes: AtomicU64,
    /// Where the timeline stands while nothing plays.
    at: AtomicU64,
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
    tracks: Vec<(usize, Listen)>,
}
impl Desk {
    fn send(&mut self, port: u16, act: Act) {
        let Some(wire) = &mut self.wire else { return };
        let set = self.set;
        let told = match wire.queue.push(Item { set, port, act }) {
            Err(_) => &wire.shared.lost,
            Ok(()) if matches!(act, Act::Hush(None)) => &wire.shared.hushes,
            Ok(()) => return,
        };
        told.fetch_add(1, Release);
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
            return desk.send(n, Act::Leave);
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
                let act = Act::Play(*track, bytes);
                desk.send(n, act);
            }
        }
    }
    /// An output has opened.
    pub fn connect(&self, wire: Option<Wire>) {
        let mut desk = self.desk();
        (desk.wire, desk.set) = (wire, 0);
        desk.tracks.clear();
    }
    /// These tracks hear these keyboards from now on, through these strips. One
    /// that no longer does, or hears another, lets go of what it holds.
    pub fn turn(&self, set: u64, tracks: Vec<(usize, Listen)>, at: u64) {
        let mut desk = self.desk();
        if let Some(wire) = &desk.wire {
            wire.shared.at.store(at, Relaxed);
        }
        if desk.set == set && desk.tracks == tracks {
            return;
        }
        // Those before may go on for a while, and new ones begin with nothing.
        if desk.set != set {
            desk.send(0, Act::Hush(None));
        } else {
            for i in 0..desk.tracks.len() {
                if !tracks.contains(&desk.tracks[i]) {
                    let track = desk.tracks[i].0;
                    desk.send(0, Act::Hush(Some(track)));
                }
            }
        }
        (desk.set, desk.tracks) = (set, tracks);
    }
    /// Lets go of everything.
    pub fn hush(&self) {
        self.desk().send(0, Act::Hush(None));
    }
}
/// The callback's end. It never waits, and takes and frees no memory.
pub struct Hands {
    queue: Consumer<Item>,
    shared: Arc<Shared>,
    lost: u64,
    hushes: u64,
}
pub fn wire() -> (Wire, Hands) {
    let (to, from) = RingBuffer::new(ROOM);
    let shared = Arc::<Shared>::default();
    let hands = Hands {
        queue: from,
        shared: shared.clone(),
        lost: 0,
        hushes: 0,
    };
    (Wire { queue: to, shared }, hands)
}
impl Hands {
    fn pop(&mut self) -> Option<Item> {
        let item = self.queue.pop().ok()?;
        self.hushes += u64::from(matches!(item.act, Act::Hush(None)));
        Some(item)
    }
    /// Plays what has come for these strips, ahead of a block of so many
    /// frames. `at` is where playback stands.
    pub fn play(&mut self, set: u64, strips: &mut Strips, at: Option<u64>, frames: usize) {
        strips.now = at.unwrap_or_else(|| self.shared.at.load(Relaxed));
        let lost = self.shared.lost.load(Acquire);
        if lost != self.lost {
            self.lost = lost;
            // All that came before the loss is among these.
            for _ in 0..ROOM {
                if self.pop().is_none() {
                    break;
                }
            }
            return strips.hush(|_| false);
        }
        let hushes = self.shared.hushes.load(Acquire);
        let (mut most, mut work) = (BLOCK, frames * WORK);
        loop {
            // Whatever is queued ahead of a hush need not be played any more,
            // so that a stop never waits for it.
            let over = self.hushes < hushes;
            if !over && (most == 0 || work == 0) {
                break;
            }
            // What is for later strips waits until they are here.
            if self.queue.peek().map_or(true, |i| i.set > set) {
                break;
            }
            let Some(item) = self.pop() else { break };
            if !over {
                most -= 1;
            }
            if item.set < set {
                continue;
            }
            match item.act {
                Act::Hush(None) => strips.hush(|_| false),
                _ if over => {}
                Act::Play(track, bytes) => {
                    work = work.saturating_sub(strips.play(track, item.port, bytes));
                }
                Act::Leave => strips.leave(item.port),
                Act::Hush(Some(track)) => strips.hush(|t| t != track),
            }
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
    fn strips() -> Result<Strips> {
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
        doc.tracks.push(keys);
        let heard = [0].into();
        let bare = doc.stripped(&heard).0;
        bare.live_strips(&path, &mut MediaPool::default(), &heard, 64)
    }
    fn desk() -> (Thru, Hands, Arc<str>) {
        let (wire, hands) = wire();
        let thru = Thru::default();
        thru.connect(Some(wire));
        thru.turn(0, vec![(0, Listen::default())], 0);
        (thru, hands, "Keys".into())
    }
    #[test]
    fn a_block_takes_no_more_work_than_it_has_time_for() -> Result<()> {
        let (mut strips, (thru, mut hands, port)) = (strips()?, desk());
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
            hands.play(0, &mut strips, None, 64);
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
        hands.play(0, &mut strips, None, 64);
        assert_eq!(hands.queue.slots(), 0);
        Ok(())
    }
    #[test]
    fn a_stop_does_not_wait_for_what_is_queued() -> Result<()> {
        for lost in [false, true] {
            let (mut strips, (thru, mut hands, port)) = (strips()?, desk());
            for round in 0..3 {
                for _ in 0..if lost { ROOM } else { 1000 } {
                    thru.play(&port, Some([0x90, 60, 100]));
                }
                thru.hush();
                if !lost {
                    // What comes behind it is played.
                    thru.play(&port, Some([0x90, 62, 100]));
                }
                hands.play(0, &mut strips, None, 64);
                assert_eq!(hands.queue.slots(), 0, "{lost} {round}");
                // The note behind it has the only end there is.
                assert_eq!(strips.play(0, 0, [0x80, 60, 0]), 0);
                let end = strips.play(0, 0, [0x80, 62, 0]);
                assert_eq!(end > 0, !lost, "{lost} {round}");
            }
        }
        Ok(())
    }
}
