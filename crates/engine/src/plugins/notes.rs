//! Effects on notes, applied while a session is prepared for playback.
use super::{Insert, Role, Spec, spec};
use crate::{Result, midi::Note};

/// Notes as the instrument of a track receives them. `scales` holds the scale
/// in force from each frame on, `room` how many notes a session may still gain.
pub fn perform(
    inserts: &[Insert],
    notes: &[Note],
    scales: &[(u64, u16)],
    room: &mut usize,
) -> Result<Vec<Note>> {
    let given = notes;
    let mut notes = notes.to_vec();
    for (place, insert) in inserts.iter().enumerate() {
        if insert.plays() {
            break;
        }
        let known = spec(&insert.plugin).filter(|s| s.role == Role::Notes);
        let Some(spec) = known.filter(|_| !insert.bypass) else {
            continue;
        };
        let v = insert.values(spec);
        let chance = |n: usize, voice: usize| chance(place, n, voice);
        let list = std::mem::take(&mut notes);
        let before = list.len();
        for (n, note) in list.into_iter().enumerate() {
            let odds = |voice| chance(n, voice);
            apply(spec, &v, note, odds, scales, |n| notes.push(n));
            if notes.len() > before + *room {
                return Err("note effects make too many notes".into());
            }
        }
        *room -= notes.len().saturating_sub(before);
    }
    // Crowds that were there before stay as they are. Removed notes hide nothing.
    let most = peak(&notes);
    if most > TOGETHER && most > peak(given) {
        return Err("note effects sound too many notes at once".into());
    }
    Ok(notes)
}
/// What one effect makes of a note.
fn apply(
    spec: &Spec,
    v: &[f32],
    note: Note,
    chance: impl Fn(usize) -> f32,
    scales: &[(u64, u16)],
    to: impl FnMut(Note),
) {
    match spec.id {
        "notestack" => stack(v, &note, chance).for_each(to),
        "pitchcontrol" => pitch(v, note, scales).into_iter().for_each(to),
        _ if v[19] as u8 == 1 => Some(note).into_iter().for_each(to),
        _ => Some(velocity(v, note, chance(0), 1.))
            .into_iter()
            .for_each(to),
    }
}
/// The same effects for notes that come one by one. Allocates only in `new`.
pub struct Touch {
    /// The place of each effect, and its settings.
    steps: Vec<(usize, &'static Spec, Vec<f32>)>,
    /// What the last strike made.
    pub notes: Vec<Note>,
    next: Vec<Note>,
    count: usize,
    /// Notes that the last strike took through all effects, itself included.
    pub work: usize,
}
impl Touch {
    pub fn new(inserts: &[Insert]) -> Self {
        let ahead = inserts.iter().take_while(|i| !i.plays()).enumerate();
        let steps = ahead.filter(|(_, i)| !i.bypass).filter_map(|(place, i)| {
            let spec = spec(&i.plugin).filter(|s| s.role == Role::Notes)?;
            Some((place, spec, i.values(spec)))
        });
        Self {
            steps: steps.collect(),
            notes: Vec::with_capacity(TOGETHER),
            next: Vec::with_capacity(TOGETHER),
            count: 0,
            work: 0,
        }
    }
    #[cfg(test)]
    pub fn size(&self) -> [usize; 2] {
        let mut both = [self.notes.capacity(), self.next.capacity()];
        both.sort_unstable();
        both
    }
    /// One release per source strike, including stacked notes. The key
    /// filter uses the input key, and the velocity range uses the release.
    pub(crate) fn release(&self, key: u8, velocity: u8, index: usize) -> Option<u8> {
        let mut off = Note {
            key,
            velocity,
            on: index,
            off: None,
            start: 0,
            stop: 0,
            channel: 0,
        };
        let mut enabled = false;
        for (place, spec, v) in &self.steps {
            if spec.id == "velocitycontrol" && v[19] > 0.5 {
                enabled = true;
                off = self::velocity(v, off, chance(*place, index, 1), 0.);
            }
        }
        enabled.then_some(off.velocity)
    }
    /// What the instrument gets for a note. More than can sound are left out.
    pub fn strike(&mut self, note: Note, scales: &[(u64, u16)]) -> &[Note] {
        let n = self.count;
        self.count = n.wrapping_add(1);
        self.notes.clear();
        self.notes.push(note);
        self.work = 1;
        for (place, spec, v) in &self.steps {
            self.next.clear();
            for note in self.notes.drain(..) {
                if self.next.len() == TOGETHER {
                    break;
                }
                let odds = |voice| chance(*place, n, voice);
                apply(spec, v, note, odds, scales, |n| {
                    if self.next.len() < TOGETHER {
                        self.next.push(n);
                    }
                });
            }
            std::mem::swap(&mut self.notes, &mut self.next);
            self.work += self.notes.len();
        }
        &self.notes
    }
}
/// Most notes of one track that may sound together once effects or instruments
/// work on them.
pub const TOGETHER: usize = 512;
/// How many notes sound at once at most.
pub fn peak(notes: &[Note]) -> usize {
    let real = notes.iter().filter(|n| n.stop > n.start);
    let ends = real.flat_map(|n| [(n.start, true), (n.stop, false)]);
    let mut ends = ends.collect::<Vec<_>>();
    // Ends come first, so notes in a row do not overlap.
    ends.sort_unstable();
    let (mut now, mut most) = (0usize, 0);
    for (_, starts) in ends {
        now = if starts { now + 1 } else { now - 1 };
        most = most.max(now);
    }
    most
}
/// Notes the effects of one session may add.
pub const ROOM: usize = 1 << 20;
/// An even spread between zero and one, the same in every pass.
fn chance(place: usize, note: usize, voice: usize) -> f32 {
    let mut x = (place as u64) << 56 ^ (voice as u64) << 48 ^ note as u64;
    for _ in 0..2 {
        x = (x ^ x >> 30).wrapping_add(0x9e37_79b9_7f4a_7c15);
        x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^= x >> 31;
    }
    (x >> 40) as f32 / (1u32 << 24) as f32
}

pub const STACK: usize = 9;
// per note: on, offset, velocity %, probability %
fn stack<'a>(
    v: &'a [f32],
    note: &'a Note,
    chance: impl Fn(usize) -> f32 + 'a,
) -> impl Iterator<Item = Note> + 'a {
    (0..STACK).filter_map(move |i| {
        let [on, offset, level, odds] = v[i * 4..][..4] else {
            return None;
        };
        if on < 0.5 || chance(i) * 100. >= odds {
            return None;
        }
        moved(note, offset as i32).map(|n| at(n, f32::from(note.velocity) * level / 100.))
    })
}
/// Notes beyond the keyboard fall silent.
fn moved(note: &Note, steps: i32) -> Option<Note> {
    let key = u8::try_from(i32::from(note.key) + steps).ok()?;
    (key < 128).then(|| Note {
        key,
        ..note.clone()
    })
}
fn at(note: Note, velocity: f32) -> Note {
    Note {
        velocity: velocity.round().clamp(1., 127.) as u8,
        ..note
    }
}
/// Pitch and velocity ranges: on, outside, low, high of each.
fn chosen(v: &[f32], note: &Note) -> bool {
    let inside = |r: &[f32], x: u8| {
        let (x, low, high) = (f32::from(x), r[2], r[3]);
        // Limits the wrong way round leave out what lies between them.
        let within = if low <= high {
            (low..=high).contains(&x)
        } else {
            x >= low || x <= high
        };
        r[0] < 0.5 || within != (r[1] > 0.5)
    };
    inside(&v[..4], note.key) && inside(&v[4..8], note.velocity)
}
// ranges, mode, octaves, semitones, from, to, all to, scale steps
fn pitch(v: &[f32], note: Note, scales: &[(u64, u16)]) -> Option<Note> {
    if !chosen(v, &note) {
        return Some(note);
    }
    let steps = match v[8] as u8 {
        0 => v[9] * 12. + v[10],
        1 => v[12] - v[11],
        2 => v[13] - f32::from(note.key),
        _ => {
            // Without a key signature there is no scale to follow.
            let now = scales.partition_point(|s| s.0 <= note.start).checked_sub(1);
            let Some(now) = now else {
                return Some(note);
            };
            return along(note, scales[now].1, v[14] as i32);
        }
    };
    moved(&note, steps as i32)
}
/// Moves by steps of a scale. Notes outside it first settle on the step below.
fn along(note: Note, scale: u16, steps: i32) -> Option<Note> {
    let member = |key: i32| scale >> key.rem_euclid(12) & 1 == 1;
    let mut key = i32::from(note.key);
    while !member(key) {
        key -= 1;
    }
    for _ in 0..steps.abs() {
        key += steps.signum();
        while !member(key) {
            key += steps.signum();
        }
    }
    let from = i32::from(note.key);
    moved(&note, key - from)
}
// ranges, mode, set, add, subtract, scale %, limit, low, high, randomize, amount %, alone
fn velocity(v: &[f32], note: Note, chance: f32, floor: f32) -> Note {
    if !chosen(v, &note) || v[8] < 0.5 && v[18] < 0.5 {
        return note;
    }
    let now = f32::from(note.velocity);
    let mut to = match v[8] as u8 {
        0 => now,
        1 => v[9],
        2 => now + v[10],
        3 => now - v[11],
        _ => now * v[12] / 100.,
    };
    if v[16] > 0.5 {
        to *= 1. + (chance * 2. - 1.) * v[17] / 100.;
    }
    if v[13] > 0.5 {
        to = to.clamp(v[14].min(v[15]), v[15].max(v[14]));
    }
    Note {
        velocity: to.round().clamp(floor, 127.) as u8,
        ..note
    }
}
