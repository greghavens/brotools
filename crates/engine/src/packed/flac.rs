//! Reading FLAC, after RFC 9639.
use super::{md5::Md5, *};
use std::io::BufReader;

pub(super) const DAMAGED: &str = "the FLAC file is damaged";

const fn sixteens() -> [u16; 256] {
    let mut all = [0; 256];
    let mut n = 0;
    while n < 256 {
        let (mut x, mut k) = ((n as u16) << 8, 0);
        while k < 8 {
            x = (x << 1) ^ if x & 0x8000 == 0 { 0 } else { 0x8005 };
            k += 1;
        }
        all[n] = x;
        n += 1;
    }
    all
}
const SIXTEENS: [u16; 256] = sixteens();
/// The checksum of sixteen bits that a frame ends with, one byte further.
pub(super) fn sixteen(old: u16, byte: u8) -> u16 {
    (old << 8) ^ SIXTEENS[usize::from((old >> 8) as u8 ^ byte)]
}
/// The one of eight bits that a header ends with.
pub(super) fn eight(old: u8, byte: u8) -> u8 {
    (0..8).fold(old ^ byte, |x, _| {
        (x << 1) ^ if x & 0x80 == 0 { 0 } else { 7 }
    })
}
/// Bits from the first of each byte on, with the checksum of what went by.
struct Bits<R> {
    file: BufReader<R>,
    held: u64,
    count: u32,
    sum: u16,
}
impl<R: Read> Bits<R> {
    fn byte(&mut self) -> Result<u8> {
        let mut one = [0];
        self.file.read_exact(&mut one).map_err(|_| DAMAGED)?;
        self.sum = sixteen(self.sum, one[0]);
        Ok(one[0])
    }
    /// At most 32 of them.
    fn take(&mut self, count: u32) -> Result<u32> {
        while self.count < count {
            self.held = (self.held << 8) | u64::from(self.byte()?);
            self.count += 8;
        }
        self.count -= count;
        let out = self.held >> self.count;
        self.held &= (1 << self.count) - 1;
        Ok(out as u32)
    }
    /// At most 33 of them, as a number with a sign.
    fn signed(&mut self, count: u32) -> Result<i64> {
        if count == 0 {
            return Ok(0);
        }
        let low = count.min(16);
        let high = i64::from(self.take(count - low)?);
        let all = (high << low) | i64::from(self.take(low)?);
        Ok((all << (64 - count)) >> (64 - count))
    }
    /// How many zeros come ahead of the next one.
    fn zeros(&mut self) -> Result<u32> {
        let mut out = 0u32;
        while self.held == 0 {
            out = out.checked_add(self.count).ok_or(DAMAGED)?;
            self.held = u64::from(self.byte()?);
            self.count = 8;
        }
        let ahead = self.held.leading_zeros() - (64 - self.count);
        self.count -= ahead + 1;
        self.held &= (1 << self.count) - 1;
        out.checked_add(ahead).ok_or(DAMAGED.into())
    }
    /// The rest of a byte has to be empty.
    fn align(&mut self) -> Result<()> {
        let empty = self.held == 0;
        (self.held, self.count) = (0, 0);
        if empty { Ok(()) } else { Err(DAMAGED.into()) }
    }
}
/// No file has more notes ahead of its audio.
const MOST_NOTES: usize = 1 << 10;
pub struct Flac<R> {
    bits: Bits<R>,
    form: Form,
    depth: u32,
    /// What the digest of the audio should come to, if the file says so.
    sum: Option<(Md5, [u8; 16])>,
    done: u64,
    blocks: u64,
    /// Whether its blocks are counted by their frames, and not one by one.
    varies: Option<bool>,
    /// All of it was checked.
    over: bool,
    sides: Vec<Vec<i64>>,
}
impl<R: Read + Seek> Flac<R> {
    pub fn new(mut file: R) -> Result<Self> {
        skip_tag(&mut file)?;
        let mut file = BufReader::with_capacity(1 << 16, file);
        let mut head = [0; 4];
        file.read_exact(&mut head)?;
        let mut info = None;
        let mut notes = 0;
        loop {
            file.read_exact(&mut head).map_err(|_| DAMAGED)?;
            let long = u32::from_be_bytes([0, head[1], head[2], head[3]]);
            if head[0] & 0x7f != 1 {
                notes += 1;
                if notes > MOST_NOTES + 1 {
                    return Err(DAMAGED.into());
                }
            }
            match head[0] & 0x7f {
                0 if info.is_none() && long == 34 => {
                    let mut own = [0; 34];
                    file.read_exact(&mut own).map_err(|_| DAMAGED)?;
                    info = Some(own);
                }
                // What the audio is like comes first of all.
                _ if info.is_none() => return Err(DAMAGED.into()),
                _ => file.seek_relative(long.into())?,
            }
            if head[0] & 0x80 != 0 {
                break;
            }
        }
        let info = info.ok_or(DAMAGED)?;
        let words = u64::from_be_bytes(info[10..18].try_into()?);
        let (rate, channels) = ((words >> 44) as u32, (words >> 41 & 7) as u16 + 1);
        let (depth, frames) = ((words >> 36 & 31) as u32 + 1, words & ((1 << 36) - 1));
        if rate == 0 || depth < 4 {
            return Err(DAMAGED.into());
        }
        let digest = <[u8; 16]>::try_from(&info[18..])?;
        let form = Form {
            rate,
            channels,
            bits: Some(depth),
            frames: Some(frames).filter(|f| *f > 0),
        };
        Ok(Self {
            bits: Bits {
                file,
                held: 0,
                count: 0,
                sum: 0,
            },
            form,
            depth,
            sum: (digest != [0; 16]).then(|| (Md5::default(), digest)),
            done: 0,
            blocks: 0,
            varies: None,
            over: false,
            sides: vec![vec![]; channels.into()],
        })
    }
    /// The file was gone through, and has so many frames of audio.
    pub fn counted(&mut self, frames: u64) {
        self.form.frames = Some(frames);
    }
    /// The header of a frame behind its first byte. Returns how many frames of audio it
    /// has, and the number for what its sides are.
    fn head(&mut self, first: u8) -> Result<(usize, u32)> {
        let mut sum = eight(0, first);
        let mut next = |bits: &mut Bits<R>| -> Result<u32> {
            let one = bits.take(8)?;
            sum = eight(sum, one as u8);
            Ok(one)
        };
        let bits = &mut self.bits;
        let second = next(bits)?;
        if first != 0xff || second & 0xfe != 0xf8 {
            return Err(DAMAGED.into());
        }
        // The last bit says how frames are counted.
        let varies = second & 1 == 1;
        let (sizes, kinds) = (next(bits)?, next(bits)?);
        // Its number, in the form of UTF-8.
        let lead = next(bits)? as u8;
        let more = lead.leading_ones();
        let mut number = u64::from(lead) & (0x7f >> more);
        for _ in 1..more.max(1) {
            number = number << 6 | u64::from(next(bits)? & 0x3f);
        }
        let wanted = if varies { self.done } else { self.blocks };
        let follows = number == wanted && *self.varies.get_or_insert(varies) == varies;
        let long = match sizes >> 4 {
            1 => 192,
            n @ 2..=5 => 144 << n,
            6 => next(bits)? + 1,
            7 => (next(bits)? << 8 | next(bits)?) + 1,
            n @ 8.. => 1 << n,
            _ => return Err(DAMAGED.into()),
        };
        const RATES: [u32; 11] = [
            88_200, 176_400, 192_000, 8_000, 16_000, 22_050, 24_000, 32_000, 44_100, 48_000, 96_000,
        ];
        let rate = match sizes & 15 {
            0 => self.form.rate,
            n @ 1..=11 => RATES[n as usize - 1],
            12 => next(bits)? * 1_000,
            13 => next(bits)? << 8 | next(bits)?,
            14 => (next(bits)? << 8 | next(bits)?) * 10,
            _ => return Err(DAMAGED.into()),
        };
        let depth = match kinds >> 1 & 7 {
            0 => self.depth,
            n => [0, 8, 12, 0, 16, 20, 24, 32][n as usize],
        };
        let sides = kinds >> 4;
        let channels = if sides < 8 { sides + 1 } else { 2 };
        next(bits)?;
        let same = rate == self.form.rate && depth == self.depth;
        let same = same && channels == u32::from(self.form.channels) && sides < 11;
        // With its own checksum behind it, what it comes to is nothing.
        if sum != 0 || !same || !follows || kinds & 1 == 1 {
            return Err(DAMAGED.into());
        }
        Ok((long as usize, sides))
    }
    /// One side of the audio, in whole numbers of so many bits.
    fn side(bits: &mut Bits<R>, out: &mut Vec<i64>, long: usize, depth: u32) -> Result<()> {
        out.clear();
        let head = bits.take(8)?;
        let spare = if head & 1 == 1 { bits.zeros()? + 1 } else { 0 };
        let depth = depth.checked_sub(spare).filter(|d| *d > 0).ok_or(DAMAGED)?;
        if head & 0x80 != 0 {
            return Err(DAMAGED.into());
        }
        match head >> 1 & 63 {
            0 => {
                let level = bits.signed(depth)?;
                out.resize(long, level);
            }
            1 => {
                for _ in 0..long {
                    out.push(bits.signed(depth)?);
                }
            }
            kind @ (8..=12 | 32..) => {
                let order = if kind < 32 { kind - 8 } else { kind - 31 } as usize;
                if order > long {
                    return Err(DAMAGED.into());
                }
                for _ in 0..order {
                    out.push(bits.signed(depth)?);
                }
                let (mut taps, mut shift) = (vec![], 0);
                if kind < 32 {
                    let fixed: [&[i64]; 5] = [&[], &[1], &[2, -1], &[3, -3, 1], &[4, -6, 4, -1]];
                    taps = fixed[order].to_vec();
                } else {
                    let fine = bits.take(4)? + 1;
                    shift = bits.signed(5)?;
                    if fine == 16 || shift < 0 {
                        return Err(DAMAGED.into());
                    }
                    for _ in 0..order {
                        taps.push(bits.signed(fine)?);
                    }
                }
                Self::residual(bits, out, long, order)?;
                // The sum of 32 products of 33 and 15 bits fits well.
                let most = 1i64 << (depth - 1);
                for n in order..long {
                    let past = out[n - order..n].iter().rev();
                    let sum = past.zip(&taps).map(|(x, t)| x * t).sum::<i64>();
                    out[n] += sum >> shift;
                    if !(-most..most).contains(&out[n]) {
                        return Err(DAMAGED.into());
                    }
                }
            }
            _ => return Err(DAMAGED.into()),
        }
        if spare > 0 {
            out.iter_mut().for_each(|x| *x <<= spare);
        }
        Ok(())
    }
    /// How far the audio is from what was foretold.
    fn residual(bits: &mut Bits<R>, out: &mut Vec<i64>, long: usize, order: usize) -> Result<()> {
        let wide = match bits.take(2)? {
            0 => 4,
            1 => 5,
            _ => return Err(DAMAGED.into()),
        };
        let parts = 1usize << bits.take(4)?;
        let each = long / parts;
        if !long.is_multiple_of(parts) || each < order {
            return Err(DAMAGED.into());
        }
        for part in 0..parts {
            let count = if part == 0 { each - order } else { each };
            let low = bits.take(wide)?;
            if low == (1 << wide) - 1 {
                let plain = bits.take(5)?;
                for _ in 0..count {
                    out.push(bits.signed(plain)?);
                }
                continue;
            }
            for _ in 0..count {
                let high = u64::from(bits.zeros()?);
                let all = (high << low) | u64::from(bits.take(low)?);
                if all > u64::from(u32::MAX) {
                    return Err(DAMAGED.into());
                }
                out.push((all >> 1) as i64 ^ -((all & 1) as i64));
            }
        }
        Ok(())
    }
}
impl<R: Read + Seek> Unpacks for Flac<R> {
    fn form(&self) -> &Form {
        &self.form
    }
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        if self.over {
            return Ok(false);
        }
        let Some(first) = self.more()? else {
            return match self.form.frames {
                Some(_) => Err("the FLAC file ends too early".into()),
                None => self.end().map(|()| false),
            };
        };
        self.bits.sum = sixteen(0, first);
        let (long, kind) = self.head(first)?;
        for (n, side) in self.sides.iter_mut().enumerate() {
            // A difference takes one bit more.
            let more = matches!((kind, n), (8, 1) | (9, 0) | (10, 1));
            let depth = self.depth + u32::from(more);
            Self::side(&mut self.bits, side, long, depth)?;
        }
        self.bits.align()?;
        self.bits.take(16)?;
        if self.bits.sum != 0 {
            return Err(DAMAGED.into());
        }
        if let (8.., [a, b]) = (kind, &mut self.sides[..]) {
            for (a, b) in a.iter_mut().zip(b) {
                (*a, *b) = match kind {
                    8 => (*a, *a - *b),
                    9 => (*a + *b, *b),
                    _ => {
                        let sum = (*a << 1) | (*b & 1);
                        ((sum + *b) >> 1, (sum - *b) >> 1)
                    }
                };
            }
        }
        self.done += long as u64;
        self.blocks += 1;
        if self.form.frames.is_some_and(|f| self.done > f) {
            return Err(DAMAGED.into());
        }
        let bytes = self.depth.div_ceil(8) as usize;
        let scale = 1. / (1u64 << (self.depth - 1)) as f64;
        let mut raw = Vec::with_capacity(long * self.sides.len() * bytes);
        out.reserve(long * self.sides.len());
        for n in 0..long {
            for side in &self.sides {
                raw.extend_from_slice(&side[n].to_le_bytes()[..bytes]);
                out.push((side[n] as f64 * scale) as f32);
            }
        }
        if let Some((sum, _)) = &mut self.sum {
            sum.update(&raw);
        }
        if self.form.frames == Some(self.done) {
            // Ahead of the last audio, as nobody has to ask for more.
            if self.more()?.is_some() {
                return Err(DAMAGED.into());
            }
            self.end()?;
        }
        Ok(true)
    }
}
impl<R: Read + Seek> Flac<R> {
    /// The first byte of the next block. None at the end, or at a tag that others can have
    /// put behind it.
    fn more(&mut self) -> Result<Option<u8>> {
        let mut next = Vec::new();
        self.bits.file.by_ref().take(1).read_to_end(&mut next)?;
        if matches!(next[..], [b'T' | b'I' | b'A']) {
            self.bits.file.by_ref().take(2).read_to_end(&mut next)?;
            return match &next[..] {
                b"TAG" | b"ID3" | b"APE" => Ok(None),
                _ => Err(DAMAGED.into()),
            };
        }
        Ok(next.first().copied())
    }
    fn end(&mut self) -> Result<()> {
        self.over = true;
        let whole = self
            .sum
            .take()
            .is_none_or(|(sum, told)| sum.finish() == told);
        match whole {
            true => Ok(()),
            false => Err("the audio of the FLAC file is not what its checksum says".into()),
        }
    }
}
