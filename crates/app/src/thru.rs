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
    Handle, MidiProperties, Strips,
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Monitor {
    transpose: i16,
    pub(crate) tonic: i32,
    pitch: brotools_engine::MidiPitch,
    velocity: i16,
    dynamics: brotools_engine::MidiDynamics,
}

impl From<MidiProperties> for Monitor {
    fn from(p: MidiProperties) -> Self {
        Self {
            transpose: p.transpose,
            pitch: p.pitch,
            tonic: 0,
            velocity: p.velocity,
            dynamics: p.dynamics,
        }
    }
}
impl Monitor {
    pub(crate) fn apply(self, [status, key, value]: [u8; 3]) -> Option<[u8; 3]> {
        let kind = status >> 4;
        if !matches!(kind, 8..=10) {
            return Some([status, key, value]);
        }
        let pitch = self.pitch.apply(key, self.transpose, self.tonic)?;
        let value = if kind == 9 && value != 0 {
            self.dynamics.apply(value, self.velocity)
        } else {
            value
        };
        Some([status, pitch, value])
    }
}

#[derive(Clone, Copy)]
struct Item {
    /// The first strips that the track went on from, as all that follow them
    /// play it the same way. See `Out::set`.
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
/// The strips that tracks are played through, and which tracks went on from what
/// other strips.
pub struct Through {
    pub set: u64,
    pub live: Handle,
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
    live: Option<Handle>,
    tracks: Vec<(usize, Listen, Monitor)>,
}
impl Desk {
    fn send(&mut self, track: usize, port: u16, bytes: Option<[u8; 3]>) {
        let (Some(wire), Some(live)) = (&mut self.wire, &self.live) else {
            return;
        };
        let item = Item {
            set: live.since(track).unwrap_or(self.set),
            track,
            cut: live.cuts.get(track).map_or(0, |c| c.load(Relaxed)),
            port,
            bytes,
        };
        if wire.queue.push(item).is_err() {
            wire.shared.lost.fetch_add(1, Release);
        }
    }
    /// The tracks that are not to go `on` let go of everything.
    fn cut(&self, on: impl Fn(&(usize, Listen, Monitor)) -> bool) {
        let Some(live) = &self.live else { return };
        for track in self.tracks.iter().filter(|t| !on(t)) {
            if let Some(cut) = live.cuts.get(track.0) {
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
            let (track, listen, monitor) = &desk.tracks[i];
            if listen.takes(&played)
                && let Some(bytes) = monitor.apply(bytes)
            {
                let track = *track;
                desk.send(track, n, Some(bytes));
            }
        }
    }
    /// An output has opened.
    pub fn connect(&self, wire: Option<Wire>) {
        let mut desk = self.desk();
        (desk.wire, desk.set) = (wire, 0);
        desk.live = None;
        desk.tracks.clear();
    }
    /// These tracks hear these keyboards from now on, through these strips. One
    /// that no longer does, or hears another, lets go of what it holds. Returns what
    /// those heard until now, and when that was over.
    pub fn turn(
        &self,
        strips: Option<Through>,
        tracks: Vec<(usize, Listen, Monitor)>,
        at: u64,
    ) -> (Instant, Vec<Listen>) {
        let mut desk = self.desk();
        if let Some(wire) = &desk.wire {
            wire.shared.at.store(at, Relaxed);
        }
        let (set, live, (last, kept)) = strips.map_or_else(Default::default, |s| {
            let Through { set, live, kept } = s;
            (set, Some(live), kept)
        });
        // Those before may go on for a while, and new ones begin with nothing,
        // unless they went on with what was held.
        let same = |t: usize| desk.set == set || desk.set == last && kept.contains(&t);
        desk.cut(|t| same(t.0) && tracks.contains(t));
        let mut gone = std::mem::take(&mut desk.tracks);
        gone.retain(|t| !tracks.iter().any(|x| (x.0, &x.1) == (t.0, &t.1)));
        (desk.set, desk.live, desk.tracks) = (set, live, tracks);
        (Instant::now(), gone.into_iter().map(|t| t.1).collect())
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
    /// What came for strips that are not here yet, so it holds up nothing that
    /// is behind it. It has room for as many as the queue.
    early: Vec<Item>,
}
pub fn wire() -> (Wire, Hands) {
    let (to, from) = RingBuffer::new(ROOM);
    let shared = Arc::<Shared>::default();
    let hands = Hands {
        queue: from,
        shared: shared.clone(),
        lost: 0,
        early: Vec::with_capacity(ROOM),
    };
    (Wire { queue: to, shared }, hands)
}
impl Hands {
    /// Plays what has come for these strips, ahead of a block of so many
    /// frames. `at` is where playback stands.
    pub fn play(&mut self, set: u64, strips: &mut Strips, at: Option<u64>, frames: usize) {
        strips.now = at.unwrap_or_else(|| self.shared.at.load(Relaxed));
        let lost = self.shared.lost.load(Acquire);
        strips.cut();
        if lost != self.lost {
            self.lost = lost;
            return self.lose(strips);
        }
        let mut left = (BLOCK, frames * WORK);
        // These came first. The messages of a track never lead back to earlier
        // strips, so none of them overtakes another.
        let mut waiting = 0;
        for n in 0..self.early.len() {
            let item = self.early[n];
            if item.set > set || left.0 == 0 || left.1 == 0 {
                self.early[waiting] = item;
                waiting += 1;
            } else {
                Self::hand(item, set, strips, &mut left);
            }
        }
        self.early.truncate(waiting);
        for _ in 0..ROOM {
            if left.0 == 0 || left.1 == 0 {
                break;
            }
            let Ok(item) = self.queue.pop() else { break };
            if item.set <= set {
                Self::hand(item, set, strips, &mut left);
            } else if self.early.len() < ROOM {
                self.early.push(item);
            } else {
                // It could be the end of a note, as with a queue that is full.
                return self.lose(strips);
            }
        }
    }
    /// Lets go of everything, as something could not be kept.
    fn lose(&mut self, strips: &mut Strips) {
        // All that came before the loss is among these.
        self.early.clear();
        for _ in 0..ROOM {
            if self.queue.pop().is_err() {
                break;
            }
        }
        strips.hush(|_| false);
    }
    /// What is over costs nothing. A track that went on takes what was for the
    /// strips before, as long as it was not cut since.
    fn hand(item: Item, set: u64, strips: &mut Strips, (most, work): &mut (usize, usize)) {
        let heeded = strips.heeds(item.track, item.set, set);
        if !heeded || !strips.reaches(item.track, item.cut) {
            return;
        }
        *most -= 1;
        *work = work.saturating_sub(match item.bytes {
            Some(bytes) => strips.play(item.track, item.port, bytes),
            None => strips.leave(item.track, item.port),
        });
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
        stacked(count, 3)
    }
    /// The same behind so many of them.
    fn stacked(count: usize, stacks: usize) -> Result<Strips> {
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
        keys.inserts = vec![stack; stacks];
        keys.inserts.push(Insert::new("organ"));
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
        let all = (0..strips.count()).map(|t| (t, Listen::default(), Monitor::default()));
        thru.turn(through(strips), all.collect(), 0);
        (thru, hands, "Keys".into())
    }
    fn through(strips: &Strips) -> Option<Through> {
        let (live, kept) = (strips.handle(), Default::default());
        Some(Through { set: 0, live, kept })
    }
    const DOWN: Option<[u8; 3]> = Some([0x90, 60, 100]);
    #[test]
    fn monitored_dynamics_leave_releases_and_pressure_unchanged() {
        let mut properties = MidiProperties::default();
        properties.dynamics.percent = 50;
        properties.dynamics.minimum = 48;
        let monitor = Monitor::from(properties);
        for (input, output) in [
            ([0x90, 60, 1], [0x90, 60, 48]),
            ([0x90, 60, 100], [0x90, 60, 82]),
            ([0x90, 60, 0], [0x90, 60, 0]),
            ([0x80, 60, 50], [0x80, 60, 50]),
            ([0xa0, 60, 50], [0xa0, 60, 50]),
        ] {
            assert_eq!(monitor.apply(input), Some(output));
        }
    }
    #[test]
    fn monitor_maps_each_track_and_releases_keys_before_changing_pitch() -> Result<()> {
        let strips = strips(2)?;
        let (thru, mut hands, port) = desk(&strips);
        let turn = |transpose| {
            thru.turn(
                through(&strips),
                vec![
                    (
                        0,
                        Listen::default(),
                        Monitor {
                            transpose,
                            velocity: 40,
                            ..Default::default()
                        },
                    ),
                    (1, Listen::default(), Monitor::default()),
                ],
                0,
            )
        };
        turn(12);
        let cut = strips.handle().cuts[0].load(Relaxed);
        for (raw, mapped) in [
            ([0x91, 60, 100], [0x91, 72, 127]),
            ([0xa1, 60, 12], [0xa1, 72, 12]),
            ([0x91, 60, 0], [0x91, 72, 0]),
            ([0x81, 60, 70], [0x81, 72, 70]),
            ([0xb1, 64, 127], [0xb1, 64, 127]),
        ] {
            thru.play(&port, Some(raw));
            assert_eq!(hands.queue.pop().unwrap().bytes, Some(mapped));
            assert_eq!(hands.queue.pop().unwrap().bytes, Some(raw));
        }
        thru.play(&port, Some([0x90, 120, 50]));
        assert_eq!(hands.queue.pop().unwrap().track, 1);
        assert!(hands.queue.pop().is_err());
        assert!(turn(-12).1.is_empty());
        assert_ne!(cut, strips.handle().cuts[0].load(Relaxed));
        Ok(())
    }
    #[test]
    fn a_keyboard_that_goes_takes_no_more_work_than_there_is_time_for() -> Result<()> {
        for hushed in [false, true] {
            let mut strips = strips(32)?;
            let (thru, mut hands, port) = desk(&strips);
            thru.play(&port, DOWN);
            while hands.queue.slots() > 0 {
                hands.play(0, &mut strips, None, 64);
            }
            thru.play(&port, None);
            // It is back at once, and this note is not part of what it left.
            thru.play(&port, Some([0x90, 62, 100]));
            hands.play(0, &mut strips, None, 64);
            let left = hands.queue.slots();
            assert!((62..64).contains(&left), "{left}");
            if hushed {
                thru.hush();
                hands.play(0, &mut strips, None, 64);
                assert_eq!(hands.queue.slots(), 0);
            }
            let mut blocks = 0;
            while hands.queue.slots() > 0 {
                let before = hands.queue.slots();
                hands.play(0, &mut strips, None, 64);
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
        let live = strips.handle();
        let turn = |first: usize| {
            let listens = [first, 1].map(|n| Listen {
                port: Some(ports[n].to_string()),
                channel: None,
            });
            let tracks = listens
                .into_iter()
                .enumerate()
                .map(|(t, l)| (t, l, Monitor::default()))
                .collect();
            let (live, kept) = (live.clone(), Default::default());
            thru.turn(Some(Through { set: 0, live, kept }), tracks, 0);
        };
        turn(0);
        thru.play(&ports[0], DOWN);
        thru.play(&ports[1], DOWN);
        for _ in 0..4 {
            hands.play(0, &mut strips, None, 64);
        }
        assert_eq!(hands.queue.slots(), 0);
        for _ in 0..500 {
            thru.play(&ports[0], Some([0x90, 64, 100]));
            thru.play(&ports[0], Some([0x80, 64, 0]));
        }
        turn(1);
        // Both tracks hear this one now.
        thru.play(&ports[1], Some([0x90, 62, 100]));
        hands.play(0, &mut strips, None, 64);
        assert_eq!(strips.play(0, 0, [0x80, 60, 0]), 0);
        hands.play(0, &mut strips, None, 64);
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
            hands.play(2, &mut last, None, 64);
        }
        for (track, held) in [(0, true), (1, false), (2, false)] {
            assert_eq!(last.play(track, 0, [0x80, 60, 0]) > 0, held, "{track}");
        }
        Ok(())
    }
    #[test]
    fn what_waits_for_later_strips_holds_up_no_other_track() -> Result<()> {
        let mut old = stacked(3, 0)?;
        let (thru, mut hands, port) = desk(&old);
        thru.play(&port, DOWN);
        while hands.queue.slots() > 0 {
            hands.play(0, &mut old, None, 64);
        }
        // Two changes are on their way. The first track goes on in both, and the
        // others are new in one of them.
        let mut next = stacked(3, 0)?;
        next.keep(&[0, 1].into(), &old.handle(), 0);
        let mut last = stacked(3, 0)?;
        last.keep(&[0, 2].into(), &next.handle(), 1);
        for (set, strips, kept) in [(1, &next, [0, 1]), (2, &last, [0, 2])] {
            let (live, kept) = (strips.handle(), (set - 1, kept.into()));
            // The track of the highest number is first in the queue.
            let tracks = [2, 1, 0].map(|t| (t, Listen::default(), Monitor::default()));
            thru.turn(Some(Through { set, live, kept }), tracks.into(), 0);
            thru.play(&port, Some([0x90, 60 + set as u8, 100]));
        }
        thru.play(&port, Some([0x80, 60, 0]));
        for _ in 0..12 {
            hands.play(0, &mut old, None, 64);
        }
        // All of its messages arrived, and nothing for later strips did.
        assert_eq!(hands.queue.slots(), 0);
        let mut held = |track, key| old.play(track, 0, [0x80, key, 0]) > 0;
        assert!(!held(0, 60) && held(0, 61) && held(0, 62));
        assert!(!held(1, 61) && !held(1, 62) && !held(2, 61) && !held(2, 62));
        // Those come in their order, once their strips are there.
        for _ in 0..12 {
            hands.play(1, &mut next, None, 64);
        }
        let mut held = |track, key| next.play(track, 0, [0x80, key, 0]) > 0;
        assert!(held(2, 61) && held(2, 62) && !held(1, 62));
        for _ in 0..12 {
            hands.play(2, &mut last, None, 64);
        }
        assert!(hands.early.is_empty());
        assert!(last.play(1, 0, [0x80, 62, 0]) > 0);
        Ok(())
    }
    #[test]
    fn too_much_for_later_strips_leaves_no_note_behind() -> Result<()> {
        let mut old = stacked(2, 0)?;
        let (thru, mut hands, port) = desk(&old);
        thru.play(&port, DOWN);
        hands.play(0, &mut old, None, 64);
        let mut next = stacked(2, 0)?;
        next.keep(&[0].into(), &old.handle(), 0);
        let turn = |tracks: &[usize]| {
            let (live, kept) = (next.handle(), (0, [0].into()));
            let tracks = tracks
                .iter()
                .map(|t| (*t, Listen::default(), Monitor::default()));
            thru.turn(Some(Through { set: 1, live, kept }), tracks.collect(), 0);
        };
        // One more than there is room for, though the queue itself never fills.
        turn(&[0, 1]);
        for _ in 0..=ROOM / 256 {
            for _ in 0..256 {
                thru.play(&port, Some([0xb0, 1, 9]));
            }
            hands.play(0, &mut old, None, 64);
        }
        assert_eq!(hands.lost, 0);
        // The end of this note was behind all of them.
        thru.play(&port, Some([0x80, 60, 0]));
        hands.play(0, &mut old, None, 64);
        assert!(hands.early.len() < ROOM);
        assert_eq!(hands.queue.slots(), 0);
        assert_eq!(old.play(0, 0, [0x80, 60, 0]), 0);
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
                hands.play(0, &mut strips, None, 64);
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
