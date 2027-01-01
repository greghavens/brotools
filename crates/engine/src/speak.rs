//! Notes for equipment outside: where a track sends what it has, and when.
use super::*;
use midi::Score;
use std::collections::{BTreeMap, VecDeque};

/// A MIDI port and one of its channels, counted from zero.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct Outlet {
    pub port: String,
    pub channel: u8,
}
/// The sound that a track asks for before it plays.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// Both halves of the bank in one number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bank: Option<u16>,
    pub number: u8,
}
impl Program {
    /// The messages for it, on the first channel.
    pub fn messages(self) -> Vec<[u8; 3]> {
        let bank = self.bank.into_iter();
        let bank = bank.flat_map(|b| [[0xb0, 0, (b >> 7) as u8], [0xb0, 32, (b & 127) as u8]]);
        bank.chain([[0xc0, self.number, 0]]).collect()
    }
}
/// Most ports and channels of one track.
pub const MOST_OUTLETS: usize = 32;
/// Something that a track does at a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Automation mutes the track, or opens it.
    Mute(bool),
    /// A message of the first channel that is no note.
    Set([u8; 3]),
    /// A note up to the frame `end`.
    Note {
        key: u8,
        velocity: u8,
        end: u64,
        release: u8,
    },
}
/// What a track has for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub track: usize,
    pub to: Vec<Outlet>,
    pub program: Option<Program>,
    /// In order of time.
    pub events: Arc<[(u64, What)]>,
    /// Frames that it plays later.
    pub later: i64,
}
impl TrackProps {
    pub(super) fn check_outlets(&self) -> Result<()> {
        let odd = |s: &Outlet| s.port.is_empty() || s.channel > 15;
        let program = self
            .program
            .is_some_and(|p| p.number > 127 || p.bank > Some(16_383));
        match self.outlets.len() > MOST_OUTLETS || self.outlets.iter().any(odd) || program {
            true => Err("invalid MIDI output".into()),
            false => Ok(()),
        }
    }
}
impl Track {
    /// Its notes are for equipment alone, as no instrument is there to play them.
    pub fn speaks_alone(&self) -> bool {
        !self.props.outlets.is_empty() && !self.inserts.iter().any(plugins::Insert::plays)
    }
}
impl Session {
    /// What goes to equipment as the session plays, without what muted clips hold.
    pub fn spoken(&self) -> Result<Vec<Spoken>> {
        let speaks = |i: usize| {
            let t = &self.tracks[i];
            !t.props.outlets.is_empty() && t.midi.is_some() && self.is_active(i)
        };
        let all = (0..self.tracks.len()).filter(|i| speaks(*i));
        let all = all.collect::<Vec<_>>();
        if all.is_empty() {
            return Ok(vec![]);
        }
        let doc = self.hushed()?;
        let score = Score::compile(&doc)?;
        let one = |i: usize| {
            let track = &doc.tracks[i];
            // Its own, and those of folders and masters, as the mixer has them.
            let mutes = self.joined_mutes(&self.reaching(i));
            let mut events = vec![];
            if automation::mute_at(&mutes, 0) {
                events.push((0, What::Mute(true)));
            }
            events.extend(mutes.iter().map(|p| (p.frame, What::Mute(p.mute))));
            let all = track.midi.iter().flat_map(|m| m.events.iter());
            // Notes that have no end yet, by channel and key.
            let mut open = BTreeMap::<(u8, u8), VecDeque<usize>>::new();
            let mut last = 0;
            for e in all {
                let frame = score.frame_at_tick(e.tick)?;
                last = frame;
                if !(0x80..0xf0).contains(&e.status) {
                    continue;
                }
                let (first, second) = (e.data[0], e.data.get(1).copied().unwrap_or(0));
                let key = (e.status & 15, first);
                match (e.status >> 4, second) {
                    (9, 1..) => {
                        open.entry(key).or_default().push_back(events.len());
                        let note = What::Note {
                            key: first,
                            velocity: second,
                            end: u64::MAX,
                            release: 64,
                        };
                        events.push((frame, note));
                    }
                    (kind @ (8 | 9), _) => {
                        let on = open.get_mut(&key).and_then(VecDeque::pop_front);
                        if let Some((_, What::Note { end, release, .. })) =
                            on.and_then(|n| events.get_mut(n))
                        {
                            (*end, *release) = (frame, if kind == 8 { second } else { 64 });
                        }
                    }
                    _ => events.push((frame, What::Set([e.status & 0xf0, first, second]))),
                }
            }
            for (_, what) in &mut events {
                if let What::Note { end, .. } = what {
                    *end = (*end).min(last);
                }
            }
            events.sort_by_key(|e| (e.0, !matches!(e.1, What::Mute(_))));
            let delay = &track.props.delay;
            Ok(Spoken {
                track: i,
                to: track.props.outlets.clone(),
                program: track.props.program,
                events: events.into(),
                later: if delay.offset_off { 0 } else { delay.offset },
            })
        };
        all.into_iter().map(one).collect()
    }
}
