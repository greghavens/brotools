//! What Bro Tools and a helper say to each other. Every message is its kind, the
//! length of what follows, and that. A length that does not fit the kind ends
//! the talk before anything is read or reserved for it.
use super::{Frame, Result};
use std::io::{Read, Write};

/// Both sides have to speak the same.
pub const VERSION: u16 = 1;
/// Frames in each block of audio.
pub const BLOCK: usize = 128;
/// The helper says this first. Whatever comes ahead of it is passed over, as a
/// program may greet with something of its own.
pub const GREETING: [u8; 8] = *b"\x00BTHELP\n";
/// How much may come ahead of it.
const NOISE: usize = 1 << 16;
/// Longest text, in bytes.
pub const TEXT: usize = 1024;
/// Longest delay a plug-in may have, in frames.
pub const LATEST: u32 = 1 << 20;
const AUDIO: usize = 12 + BLOCK * 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Block {
    /// Counts all blocks.
    pub number: u64,
    /// Counts the jumps of playback. Nothing sounds across one.
    pub turn: u32,
    pub audio: [Frame; BLOCK],
}
impl Default for Block {
    fn default() -> Self {
        Self {
            number: u64::MAX,
            turn: 0,
            audio: [[0.; 2]; BLOCK],
        }
    }
}
// Nearly all of them are audio.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Open { version: u16, rate: u32, id: String },
    Audio(Block),
}
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Ready {
        version: u16,
        latency: u32,
    },
    Refused(String),
    Audio(Block),
    /// The plug-in wants another delay, which takes a new start.
    Latency(u32),
}

/// Writes a message at once, through a buffer that is used again.
fn send(to: &mut impl Write, kind: u8, fill: impl FnOnce(&mut Vec<u8>)) -> Result<()> {
    let mut all = Vec::with_capacity(5 + AUDIO);
    all.extend([kind, 0, 0, 0, 0]);
    fill(&mut all);
    let length = u32::try_from(all.len() - 5)?;
    all[1..5].copy_from_slice(&length.to_le_bytes());
    to.write_all(&all)?;
    Ok(to.flush()?)
}
fn put_audio(all: &mut Vec<u8>, block: &Block) {
    all.extend(block.number.to_le_bytes());
    all.extend(block.turn.to_le_bytes());
    let samples = block.audio.iter().flatten();
    all.extend(samples.flat_map(|x| x.to_le_bytes()));
}
fn put_text(all: &mut Vec<u8>, text: &str) {
    all.extend(&text.as_bytes()[..text.floor_char_boundary(TEXT)]);
}
/// Takes what a message holds from its front.
struct Body(Vec<u8>);
impl Body {
    /// The kind of the next message, and what it holds, if that is as long as
    /// `fits` says.
    fn read(from: &mut impl Read, fits: impl Fn(u8, usize) -> bool) -> Result<(u8, Self)> {
        let mut head = [0; 5];
        from.read_exact(&mut head)?;
        let [kind, length @ ..] = head;
        let length = usize::try_from(u32::from_le_bytes(length))?;
        if !fits(kind, length) {
            return Err(format!("message {kind} of {length} bytes makes no sense").into());
        }
        let mut body = vec![0; length];
        from.read_exact(&mut body)?;
        Ok((kind, Self(body)))
    }
    fn part<const N: usize>(&self, at: usize) -> Result<[u8; N]> {
        let part = self.0.get(at..at + N).ok_or("a message is cut short")?;
        Ok(part.try_into()?)
    }
    fn audio(&self) -> Result<Block> {
        let mut block = Block {
            number: u64::from_le_bytes(self.part(0)?),
            turn: u32::from_le_bytes(self.part(8)?),
            ..Block::default()
        };
        for (n, x) in block.audio.iter_mut().flatten().enumerate() {
            *x = f32::from_le_bytes(self.part(12 + n * 4)?);
        }
        Ok(block)
    }
    fn text(&self, at: usize) -> Result<String> {
        let text = self.0.get(at..).ok_or("a message is cut short")?;
        Ok(std::str::from_utf8(text)?.into())
    }
    fn latency(&self, at: usize) -> Result<u32> {
        let late = u32::from_le_bytes(self.part(at)?);
        match late <= LATEST {
            true => Ok(late),
            false => Err(format!("a delay of {late} frames is too long").into()),
        }
    }
}
impl Ask {
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        match self {
            Self::Open { version, rate, id } => send(to, 1, |all| {
                all.extend(version.to_le_bytes());
                all.extend(rate.to_le_bytes());
                put_text(all, id);
            }),
            Self::Audio(block) => send(to, 2, |all| put_audio(all, block)),
        }
    }
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let fits = |kind, length| match kind {
            1 => (6..=6 + TEXT).contains(&length),
            2 => length == AUDIO,
            _ => false,
        };
        let (kind, body) = Body::read(from, fits)?;
        Ok(match kind {
            1 => Self::Open {
                version: u16::from_le_bytes(body.part(0)?),
                rate: u32::from_le_bytes(body.part(2)?),
                id: body.text(6)?,
            },
            _ => Self::Audio(body.audio()?),
        })
    }
}
impl Answer {
    pub fn write(&self, to: &mut impl Write) -> Result<()> {
        match self {
            Self::Ready { version, latency } => send(to, 1, |all| {
                all.extend(version.to_le_bytes());
                all.extend(latency.to_le_bytes());
            }),
            Self::Refused(why) => send(to, 2, |all| put_text(all, why)),
            Self::Audio(block) => send(to, 3, |all| put_audio(all, block)),
            Self::Latency(late) => send(to, 4, |all| all.extend(late.to_le_bytes())),
        }
    }
    pub fn read(from: &mut impl Read) -> Result<Self> {
        let fits = |kind, length| match kind {
            1 => length == 6,
            2 => length <= TEXT,
            3 => length == AUDIO,
            4 => length == 4,
            _ => false,
        };
        let (kind, body) = Body::read(from, fits)?;
        Ok(match kind {
            1 => Self::Ready {
                version: u16::from_le_bytes(body.part(0)?),
                latency: body.latency(2)?,
            },
            2 => Self::Refused(body.text(0)?),
            3 => Self::Audio(body.audio()?),
            _ => Self::Latency(body.latency(0)?),
        })
    }
}
/// Reads up to the end of the greeting.
pub fn greeted(from: &mut impl Read) -> Result<()> {
    let mut last = [0; GREETING.len()];
    for _ in 0..NOISE {
        last.rotate_left(1);
        from.read_exact(&mut last[GREETING.len() - 1..])?;
        if last == GREETING {
            return Ok(());
        }
    }
    Err("the helper does not greet".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Block {
        let mut block = Block {
            number: 1 << 40,
            turn: 7,
            ..Block::default()
        };
        for (n, x) in block.audio.iter_mut().flatten().enumerate() {
            *x = n as f32 / -3.;
        }
        block
    }
    #[test]
    fn what_is_said_is_understood() -> Result<()> {
        let id = "ä".repeat(TEXT);
        let asks = [
            Ask::Open {
                version: VERSION,
                rate: 48_000,
                id: "test/half".into(),
            },
            Ask::Audio(block()),
        ];
        let answers = [
            Answer::Ready {
                version: 9,
                latency: LATEST,
            },
            Answer::Refused("no".into()),
            Answer::Audio(block()),
            Answer::Latency(3),
        ];
        let mut all = vec![];
        asks.iter().try_for_each(|a| a.write(&mut all))?;
        let mut from = &all[..];
        for a in &asks {
            assert_eq!(Ask::read(&mut from)?, *a);
        }
        assert!(from.is_empty());
        all.clear();
        answers.iter().try_for_each(|a| a.write(&mut all))?;
        let mut from = &all[..];
        for a in &answers {
            assert_eq!(Answer::read(&mut from)?, *a);
        }
        // A long text is cut between two letters.
        all.clear();
        Answer::Refused(id.clone()).write(&mut all)?;
        let read = Answer::read(&mut &all[..])?;
        assert_eq!(read, Answer::Refused(id[..TEXT].into()));
        Ok(())
    }
    #[test]
    fn nonsense_is_refused_before_it_is_read() {
        let long = u32::MAX.to_le_bytes();
        for kind in 0..=255 {
            let head = [&[kind][..], &long].concat();
            assert!(Ask::read(&mut &head[..]).is_err());
            // Not for want of more bytes, but at once.
            let e = Answer::read(&mut &head[..]).unwrap_err().to_string();
            assert!(e.contains("no sense"), "{kind} {e}");
        }
        // Every message, cut short anywhere or with a byte changed.
        let mut all = vec![];
        Answer::Audio(block()).write(&mut all).unwrap();
        for n in 0..all.len() {
            assert!(Answer::read(&mut &all[..n]).is_err(), "{n}");
        }
        for message in [
            Answer::Ready {
                version: 1,
                latency: 0,
            },
            Answer::Latency(1),
            Answer::Refused("ab".into()),
        ] {
            let mut all = vec![];
            message.write(&mut all).unwrap();
            for n in 0..all.len() {
                for byte in 0..=255 {
                    let mut all = all.clone();
                    all[n] = byte;
                    if let Ok(Answer::Ready { latency, .. } | Answer::Latency(latency)) =
                        Answer::read(&mut &all[..])
                    {
                        assert!(latency <= LATEST);
                    }
                }
            }
        }
    }
    #[test]
    fn a_greeting_is_found_behind_other_words() {
        let all = [&b"running 1 test\n\x00BTHE"[..], &GREETING, b"x"].concat();
        let mut from = &all[..];
        greeted(&mut from).unwrap();
        assert_eq!(from, b"x");
        assert!(greeted(&mut &vec![0; NOISE * 2][..]).is_err());
        assert!(greeted(&mut &b"BTHELP"[..]).is_err());
    }
}
