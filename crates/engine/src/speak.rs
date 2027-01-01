//! Notes for equipment outside: where a track sends what it has, and when.
use super::*;
use automation::MutePoint;
use midi::Score;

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
/// What a track has for them.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub track: usize,
    pub to: Vec<Outlet>,
    pub program: Option<Program>,
    /// Every message of a channel and its frame, in order. All are on the first channel.
    pub events: Arc<[(u64, [u8; 3])]>,
    /// Frames that it plays later.
    pub later: i64,
    mutes: Arc<[MutePoint]>,
}
impl Spoken {
    /// Whether its automation mutes it there.
    pub fn is_mute_at(&self, frame: u64) -> bool {
        !self.mutes.is_empty() && automation::mute_at(&self.mutes, frame)
    }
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
            let (track, mut events) = (&doc.tracks[i], vec![]);
            for e in track.midi.iter().flat_map(|m| m.events.iter()) {
                if (0x80..0xf0).contains(&e.status) {
                    let second = e.data.get(1).copied().unwrap_or(0);
                    let bytes = [e.status & 0xf0, e.data[0], second];
                    events.push((score.frame_at_tick(e.tick)?, bytes));
                }
            }
            let delay = &track.props.delay;
            Ok(Spoken {
                track: i,
                to: track.props.outlets.clone(),
                program: track.props.program,
                events: events.into(),
                later: if delay.offset_off { 0 } else { delay.offset },
                mutes: track.mute_points.clone(),
            })
        };
        all.into_iter().map(one).collect()
    }
}
/// 24 pulses in a quarter note, as MIDI Beat Clock counts them from the first bar on.
#[derive(Clone, Default)]
pub struct Pulses(Option<(midi::Clock, u32)>);
impl Pulses {
    pub fn new(score: &Score, rate: u32) -> Self {
        Self(Some((score.timing(rate), rate)))
    }
    /// The frame of this pulse.
    pub fn frame(&self, pulse: u64) -> Option<u64> {
        let clock = &self.0.as_ref()?.0;
        let place = i128::from(pulse) * i128::from(clock.ppq);
        clock.frame_at(place, 24).ok()?
    }
    /// The first pulse that is not ahead of this frame.
    pub fn from(&self, frame: u64) -> Option<u64> {
        let clock = &self.0.as_ref()?.0;
        let place = clock.place(frame, 24).ok()?.max(0);
        let near = u64::try_from(place / i128::from(clock.ppq)).ok()?;
        (near.saturating_sub(1)..near + 3).find(|p| self.frame(*p).is_some_and(|f| f >= frame))
    }
}
