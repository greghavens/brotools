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
        if wire.queue.push(Item { set, port, act }).is_err() {
            wire.shared.lost.fetch_add(1, Release);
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
    /// Plays what has come for these strips. `at` is where playback stands.
    pub fn play(&mut self, set: u64, strips: &mut Strips, at: Option<u64>) {
        strips.now = at.unwrap_or_else(|| self.shared.at.load(Relaxed));
        let lost = self.shared.lost.load(Acquire);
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
        for _ in 0..BLOCK {
            // What is for later strips waits until they are here.
            let Ok(&Item { set: to, port, act }) = self.queue.peek() else {
                break;
            };
            if to > set {
                break;
            }
            let _ = self.queue.pop();
            if to < set {
                continue;
            }
            match act {
                Act::Play(track, bytes) => strips.play(track, port, bytes),
                Act::Leave => strips.leave(port),
                Act::Hush(None) => strips.hush(|_| false),
                Act::Hush(Some(track)) => strips.hush(|t| t != track),
            }
        }
    }
}
