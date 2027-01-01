//! Reading MP3: Layer III after ISO/IEC 11172-3 and, for lower rates, 13818-3. What cannot be
//! read of a damaged file is silent for as long as it lasts.
use super::{
    flac::sixteen,
    mp3_tables::{LONG, PAIRS, QUADS_A, QUADS_B, SHORT, WINDOW},
    *,
};
use std::{f64::consts::PI, ops::Range, sync::OnceLock};

/// Lines of a granule, which are as many frames of audio.
const LINES: usize = 576;
/// No frame is longer, at any rate that has a name or has none.
const MOST: usize = 1 << 13;
/// More than this between two frames is the end.
const STRAY: u64 = 1 << 20;
/// Frames of audio that a decoder is behind.
const LATE: u64 = 529;
type Lines = [f32; LINES];

/// What every frame says ahead of its audio.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Head {
    /// 0 for the rates of the first standard, 1 for half of them and 2 for a quarter.
    low: usize,
    guarded: bool,
    /// Which one of the named bit rates, or 0 for any other.
    bits: usize,
    rate: usize,
    padded: bool,
    mono: bool,
    /// Sides as sum and difference, and one side with the places of the other.
    middle: bool,
    places: bool,
}
impl Head {
    fn read(b: &[u8]) -> Option<Self> {
        let b = b.first_chunk::<4>()?;
        let low = match b[1] >> 3 & 3 {
            3 => 0,
            2 => 1,
            0 => 2,
            _ => return None,
        };
        let (bits, rate) = (usize::from(b[2] >> 4), usize::from(b[2] >> 2 & 3));
        let third = b[0] == 0xff && b[1] & 0xe6 == 0xe2;
        if !third || bits == 15 || rate == 3 || b[3] & 3 == 2 {
            return None;
        }
        let joint = b[3] >> 6 == 1;
        Some(Self {
            low,
            guarded: b[1] & 1 == 0,
            bits,
            rate,
            padded: b[2] & 2 != 0,
            mono: b[3] >> 6 == 3,
            middle: joint && b[3] & 0x20 != 0,
            places: joint && b[3] & 0x10 != 0,
        })
    }
    /// It can be of the same file.
    fn goes_with(&self, other: &Self) -> bool {
        let own = |h: &Self| (h.low, h.rate, h.mono, h.bits == 0);
        own(self) == own(other)
    }
    fn hertz(&self) -> u32 {
        [44_100, 48_000, 32_000][self.rate] >> self.low
    }
    fn granules(&self) -> usize {
        if self.low == 0 { 2 } else { 1 }
    }
    /// Bytes of the whole frame. None without a bit rate that has a name.
    fn bytes(&self) -> Option<usize> {
        const RATES: [[usize; 14]; 2] = [
            [
                32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
            ],
            [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        ];
        let rate = RATES[self.low.min(1)][self.bits.checked_sub(1)?] * 1_000;
        let bytes = rate * 72 * self.granules() / self.hertz() as usize;
        Some(bytes + usize::from(self.padded))
    }
    /// Bytes of what tells how the audio is packed.
    fn side(&self) -> usize {
        match (self.low, self.mono) {
            (0, false) => 32,
            (0, true) | (_, false) => 17,
            _ => 9,
        }
    }
    /// Whether the checksum of a frame is right, if it has one.
    fn is_sound(&self, bytes: &[u8]) -> bool {
        let Some(own) = bytes.get(..6 + self.side()).filter(|_| self.guarded) else {
            return !self.guarded;
        };
        let all = own[2..4].iter().chain(&own[6..]);
        let sum = all.fold(0xffff, |sum, b| sixteen(sum, *b));
        sum.to_be_bytes() == own[4..6]
    }
    /// Where that begins.
    fn start(&self) -> usize {
        if self.guarded { 6 } else { 4 }
    }
}
/// The frames of a file, one after the other.
struct Frames<R> {
    file: R,
    held: Vec<u8>,
    at: usize,
    /// Where `held` begins in the file.
    from: u64,
    over: bool,
    first: Option<Head>,
    /// Bytes of a frame without padding where the bit rate has no name.
    free: Option<usize>,
    /// The last frame ended here.
    sure: bool,
    /// So many bytes that are no frame may lie between two.
    most: u64,
}
impl<R: Read + Seek> Frames<R> {
    fn new(mut file: R) -> Result<Self> {
        skip_tag(&mut file)?;
        let from = file.stream_position()?;
        Ok(Self {
            file,
            held: vec![],
            at: 0,
            from,
            over: false,
            first: None,
            free: None,
            sure: false,
            most: STRAY,
        })
    }
    /// Has so many bytes from here on, unless the file ends before.
    fn fill(&mut self, count: usize) -> Result<&[u8]> {
        if self.held.len() - self.at < count && !self.over {
            self.held.drain(..self.at);
            self.from += self.at as u64;
            self.at = 0;
            let more = (&mut self.file).take(1 << 16);
            let before = self.held.len();
            { more }.read_to_end(&mut self.held)?;
            self.over = self.held.len() - before < 1 << 16;
        }
        Ok(&self.held[self.at..])
    }
    /// How long the frame is that would begin here, if the next one shows that it does.
    fn here(&mut self) -> Result<Option<(Head, usize)>> {
        let (first, free, sure) = (self.first, self.free, self.sure);
        let rest = self.fill(5 * MOST)?;
        let Some(head) = Head::read(rest) else {
            return Ok(None);
        };
        if first.is_some_and(|f| !f.goes_with(&head)) {
            return Ok(None);
        }
        let least = head.start() + head.side();
        let goes = |at: usize| {
            let next = rest.get(at..).and_then(Head::read);
            next.is_some_and(|n| n.goes_with(&head))
        };
        let named = head.bytes();
        let known = named.or(free.map(|f| f + usize::from(head.padded)));
        if let Some(bytes) = known {
            // By itself it can be anything that looks like a frame.
            let alone = first.is_none() && bytes == rest.len();
            let good = bytes >= least && (sure || alone || goes(bytes));
            return Ok(good.then_some((head, bytes)));
        }
        // What looks like a header can be audio. All that follow have to be as far apart.
        let apart = |n: usize| {
            let (free, mut at) = (n - usize::from(head.padded), n);
            goes(n)
                && (0..rest.len() / free + 1).all(|_| {
                    if at + 4 > rest.len() {
                        return true;
                    }
                    let rest = rest.get(at..).unwrap_or_default();
                    let next = Head::read(rest).filter(|h| h.goes_with(&head));
                    at += next.map_or(0, |h| free + usize::from(h.padded));
                    next.is_some() || rest.is_empty() || rest.starts_with(b"TAG")
                })
        };
        let found = (least..MOST).find(|&n| apart(n));
        Ok(found.map(|n| (head, n)))
    }
    /// The next frame, from its first byte on.
    fn next(&mut self) -> Result<Option<(Head, Vec<u8>)>> {
        let mut stray = 0;
        loop {
            if let Some((head, bytes)) = self.here()? {
                if self.fill(bytes)?.len() < bytes {
                    // The file was cut off in it.
                    return Err("truncated MP3 frame".into());
                }
                if head.bits == 0 {
                    self.free.get_or_insert(bytes - usize::from(head.padded));
                }
                self.first.get_or_insert(head);
                let own = self.fill(bytes)?[..bytes].to_vec();
                self.at += bytes;
                self.sure = true;
                return Ok(Some((head, own)));
            }
            stray += 1;
            self.sure = false;
            self.free = None;
            if self.fill(1)?.is_empty() || stray > self.most {
                return Ok(None);
            }
            self.at += 1;
        }
    }
}
/// Bits from the first of each byte on. Behind the end there are zeros.
#[derive(Clone, Copy)]
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Bits<'_> {
    /// At most 24 of them.
    fn take(&mut self, count: u32) -> u32 {
        let from = self.at / 8;
        let word = (0..4).fold(0, |w, n| {
            w << 8 | u32::from(self.bytes.get(from + n).copied().unwrap_or(0))
        });
        let out = (word << (self.at % 8)).checked_shr(32 - count).unwrap_or(0);
        self.at += count as usize;
        out
    }
    fn flag(&mut self) -> bool {
        self.take(1) == 1
    }
}
/// How a granule of one side is packed.
#[derive(Clone, Copy, Default)]
struct Side {
    /// Bits of its factors and its lines.
    bits: usize,
    pairs: usize,
    gain: u32,
    factors: u32,
    /// The form of its blocks. Two stands for three short ones.
    form: u32,
    mixed: bool,
    codes: [usize; 3],
    window: [u32; 3],
    /// Where the second code and the third one begin.
    turns: [usize; 2],
    lifted: bool,
    coarse: bool,
    quads: bool,
}
/// Of each band, and of each window of a short one. The last ones have none of their own.
#[derive(Clone, Copy, Default)]
struct Factors {
    long: [u8; 22],
    short: [[u8; 3]; 13],
    /// The upper bands have more.
    lifted: bool,
    /// Each that stands for no place, where the factors tell the places of a side.
    no_long: [bool; 22],
    no_short: [[bool; 3]; 13],
}
struct Bands {
    long: [usize; 23],
    short: [usize; 14],
}
/// Places on one of the two codes: the next places, or a value below zero.
struct Code(Vec<[i16; 2]>);
impl Code {
    fn new(all: &[u32]) -> Self {
        let mut tree = vec![[0i16; 2]];
        for (value, own) in all.iter().enumerate() {
            let (long, code) = (own >> 16, own & 0xffff);
            let mut at = 0;
            for n in (0..long).rev() {
                let bit = (code >> n & 1) as usize;
                if n == 0 {
                    tree[at][bit] = -1 - value as i16;
                } else {
                    if tree[at][bit] == 0 {
                        tree[at][bit] = tree.len() as i16;
                        tree.push([0; 2]);
                    }
                    at = tree[at][bit] as usize;
                }
            }
        }
        Self(tree)
    }
    fn next(&self, bits: &mut Bits) -> usize {
        let mut at = 0;
        loop {
            let next = self.0[at][usize::from(bits.flag())];
            if next < 0 {
                return (-1 - next) as usize;
            }
            at = next as usize;
        }
    }
}
/// All that is worked out once.
struct Tables {
    codes: [Option<(Code, usize, u32)>; 32],
    quads: [Code; 2],
    bands: [Bands; 9],
    /// Each whole number to the power of four thirds.
    powers: Vec<f32>,
    /// The turns back into time, for 18 lines and for 6.
    long: Vec<[f32; 18]>,
    short: Vec<[f32; 6]>,
    windows: [[f32; 36]; 4],
    /// The turn from 32 bands, and the window behind it.
    turn: Vec<[f32; 32]>,
    window: Vec<f32>,
    alias: [[f32; 2]; 8],
}
fn tables() -> &'static Tables {
    static ALL: OnceLock<Tables> = OnceLock::new();
    ALL.get_or_init(|| {
        let bands = |n: usize| {
            let mut out = Bands {
                long: [LINES; 23],
                short: [LINES / 3; 14],
            };
            (out.long[0], out.short[0]) = (0, 0);
            for (k, wide) in LONG[n].iter().enumerate() {
                out.long[k + 1] = out.long[k] + usize::from(*wide);
            }
            for (k, wide) in SHORT[n].iter().enumerate() {
                out.short[k + 1] = out.short[k] + usize::from(*wide);
            }
            out
        };
        // The cosines that turn `half` lines into twice as many frames.
        let cosine = |i: usize, k: usize, half: usize| {
            let turn = (2 * i + 1 + half) * (2 * k + 1);
            (PI / (4 * half) as f64 * turn as f64).cos() as f32
        };
        let arch = |i: usize, long: f64| (PI / long * (i as f64 + 0.5)).sin();
        let window = |form: usize| {
            std::array::from_fn(|i| {
                let own = match (form, i) {
                    (1, 18..24) | (3, 12..18) => 1.,
                    (1, 24..30) => arch(i - 18, 12.),
                    (1, 30..) | (3, 0..6) => 0.,
                    (3, 6..12) => arch(i - 6, 12.),
                    (2, 0..12) => arch(i, 12.),
                    (2, _) => 0.,
                    _ => arch(i, 36.),
                };
                own as f32
            })
        };
        let alias = [
            -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037f64,
        ];
        Tables {
            codes: PAIRS.map(|own| {
                let (all, more) = own?;
                Some((Code::new(all), all.len().isqrt(), more))
            }),
            quads: [Code::new(&QUADS_A), Code::new(&QUADS_B)],
            bands: std::array::from_fn(bands),
            powers: (0..8_207)
                .map(|n| f64::from(n).powf(4. / 3.) as f32)
                .collect(),
            long: (0..36)
                .map(|i| std::array::from_fn(|k| cosine(i, k, 18)))
                .collect(),
            short: (0..12)
                .map(|i| std::array::from_fn(|k| cosine(i, k, 6)))
                .collect(),
            windows: std::array::from_fn(window),
            turn: (0..64)
                .map(|i| {
                    let own = |k: usize| (PI / 64. * ((16 + i) * (2 * k + 1)) as f64).cos() as f32;
                    std::array::from_fn(own)
                })
                .collect(),
            window: WINDOW.iter().map(|d| *d as f32 / 65_536.).collect(),
            alias: alias.map(|c| {
                let whole = (1. + c * c).sqrt();
                [(1. / whole) as f32, (c / whole) as f32]
            }),
        }
    })
}
/// What a side remembers from one granule to the next.
struct Past {
    /// The second half of each block.
    over: [[f32; 18]; 32],
    /// The last 16 turns of 64, the newest from `at` on.
    turns: Vec<f32>,
    at: usize,
}
pub struct Mp3<R> {
    frames: Frames<R>,
    form: Form,
    /// Bytes of audio that the frames before this one had room for.
    room: Vec<u8>,
    past: Vec<Past>,
    factors: [Factors; 2],
    /// Frames of audio that are left out ahead, and that are still to come.
    skip: u64,
    left: u64,
    /// The first frame is no audio, but tells about the file.
    told: bool,
}
/// Whether frames begin here, not far behind whatever else there is.
pub fn begins(file: &mut (impl Read + Seek)) -> Result<bool> {
    let mut frames = Frames::new(file)?;
    frames.most = 1 << 12;
    Ok(frames.next()?.is_some())
}
/// What is known of a file once it was gone through.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// Where the first frame begins.
    start: u64,
    first: Head,
    free: Option<usize>,
    told: bool,
    skip: u64,
    left: u64,
    /// Frames whose checksum is wrong.
    pub damaged: u64,
}
/// Its rate and its channels, by its first frame alone.
pub fn glance(file: impl Read + Seek) -> Result<(u32, u16)> {
    let mut frames = Frames::new(file)?;
    frames.most = 1 << 12;
    let (head, _) = frames.next()?.ok_or(NONE)?;
    Ok((head.hertz(), if head.mono { 1 } else { 2 }))
}
const NONE: &str = "this is no MP3 file, or a damaged one";
impl Layout {
    /// Goes through all of it, to know how long it is.
    pub fn of(file: impl Read + Seek, go_on: &dyn Fn() -> Result<()>) -> Result<Self> {
        let mut frames = Frames::new(file)?;
        let (mut count, mut notes, mut damaged, mut start) = (0u64, None, 0, 0);
        while let Some((head, bytes)) = frames.next()? {
            go_on()?;
            if count == 0 {
                start = frames.from + (frames.at - bytes.len()) as u64;
                notes = Notes::read(&head, &bytes);
            }
            let plays = count > 0 || notes.is_none();
            damaged += u64::from(plays && !head.is_sound(&bytes));
            count += 1;
        }
        let first = frames.first.ok_or(NONE)?;
        let told = notes.is_some();
        let whole = (count - u64::from(told)) * (first.granules() * LINES) as u64;
        let (mut skip, mut left) = (0, whole);
        if let Some([ahead, behind]) = notes.and_then(|n| n.room) {
            let own = whole.saturating_sub(ahead + behind);
            if own > 0 {
                // The rest of the audio comes that much later.
                (skip, left) = (ahead + LATE, own);
            }
        }
        if left == 0 {
            return Err("the MP3 file has no audio".into());
        }
        Ok(Self {
            start,
            first,
            free: frames.free,
            told,
            skip,
            left,
            damaged,
        })
    }
}
impl<R: Read + Seek> Mp3<R> {
    pub fn new(file: R, known: Layout) -> Result<Self> {
        let mut frames = Frames::new(file)?;
        frames.file.seek(SeekFrom::Start(known.start))?;
        (frames.first, frames.free) = (Some(known.first), known.free);
        frames.sure = true;
        let past = || Past {
            over: [[0.; 18]; 32],
            turns: vec![0.; 1024],
            at: 0,
        };
        let channels = if known.first.mono { 1 } else { 2 };
        Ok(Self {
            frames,
            form: Form {
                rate: known.first.hertz(),
                channels,
                bits: None,
                frames: Some(known.left),
            },
            room: vec![],
            past: (0..channels).map(|_| past()).collect(),
            factors: Default::default(),
            skip: known.skip,
            left: known.left,
            told: known.told,
        })
    }
    /// The audio of a frame, a list for each side. Silence where it cannot be read.
    fn unpack(&mut self, head: &Head, bytes: &[u8]) -> Vec<Vec<f32>> {
        let all = tables();
        let sides = self.past.len();
        let begin = head.start();
        let mut out = vec![Vec::with_capacity(head.granules() * LINES); sides];
        let empty = Bits { bytes: &[], at: 0 };
        let mut bits = bytes
            .get(begin..)
            .map_or(empty, |bytes| Bits { bytes, at: 0 });
        let sound = head.is_sound(bytes);
        let back = bits.take(if head.low == 0 { 9 } else { 8 }) as usize;
        bits.take(match (head.low, head.mono) {
            (0, true) => 5,
            (0, false) => 3,
            (_, true) => 1,
            _ => 2,
        });
        let mut shared = [[false; 4]; 2];
        if head.low == 0 {
            for side in &mut shared[..sides] {
                side.iter_mut().for_each(|s| *s = bits.flag());
            }
        }
        let bands = &all.bands[head.low * 3 + head.rate];
        let mut packed = [[Side::default(); 2]; 2];
        for granule in &mut packed[..head.granules()] {
            for side in granule[..sides].iter_mut().filter(|_| sound) {
                *side = Side::read(&mut bits, head, bands);
            }
        }
        // What is packed begins in the room of the frames before.
        let had = self.room.len();
        let own = bytes.get(begin + head.side()..).unwrap_or_default();
        self.room.extend_from_slice(own);
        let room = std::mem::take(&mut self.room);
        let mut at = had.checked_sub(back).map(|from| from * 8);
        at = at.filter(|_| sound);
        for (n, granule) in packed[..head.granules()].iter().enumerate() {
            let mut lines = [[0.; LINES]; 2];
            let mut good = at.is_some();
            for (k, side) in granule[..sides].iter().enumerate() {
                let Some(from) = at else { break };
                let end = from + side.bits;
                let mut bits = Bits {
                    bytes: &room,
                    at: from,
                };
                good &= end <= room.len() * 8;
                good &= good && {
                    let keeps = if n == 1 { shared[k] } else { [false; 4] };
                    let right = head.places && k == 1;
                    side.factors(&mut bits, head, right, keeps, &mut self.factors[k]);
                    side.lines(
                        &mut bits,
                        end,
                        (head.low, bands),
                        &self.factors[k],
                        &mut lines[k],
                    )
                };
                at = Some(end);
            }
            if !good {
                lines = [[0.; LINES]; 2];
            } else if sides == 2 {
                join(&mut lines, head, &granule[1], bands, &self.factors[1]);
            }
            for (k, past) in self.past.iter_mut().enumerate() {
                past.sound(&mut lines[k], &granule[k], (head.low, bands), &mut out[k]);
            }
        }
        self.room = room;
        let old = self.room.len().saturating_sub(511);
        self.room.drain(..old);
        out
    }
}
impl Side {
    fn read(bits: &mut Bits, head: &Head, bands: &Bands) -> Self {
        let mut own = Self {
            bits: bits.take(12) as usize,
            pairs: bits.take(9) as usize,
            gain: bits.take(8),
            factors: bits.take(if head.low == 0 { 4 } else { 9 }),
            ..Self::default()
        };
        if bits.flag() {
            own.form = bits.take(2);
            own.mixed = bits.flag() && own.form == 2;
            for code in &mut own.codes[..2] {
                *code = bits.take(5) as usize;
            }
            own.window = std::array::from_fn(|_| bits.take(3));
            // Three short bands, or eight long ones.
            let turn = if own.form == 2 {
                3 * bands.short[3]
            } else {
                bands.long[8]
            };
            own.turns = [turn, LINES];
        } else {
            own.codes = std::array::from_fn(|_| bits.take(5) as usize);
            let first = bits.take(4) as usize + 1;
            let second = first + bits.take(3) as usize + 1;
            own.turns = [first, second].map(|n| bands.long[n.min(22)]);
        }
        own.lifted = head.low == 0 && bits.flag();
        own.coarse = bits.flag();
        own.quads = bits.flag();
        own
    }
    fn is_short(&self) -> bool {
        self.form == 2
    }
    /// Long bands that are ahead of short ones, and the first of those.
    fn mix(&self, low: usize) -> (usize, usize) {
        match (self.is_short(), self.mixed) {
            (false, _) => (22, 13),
            (true, false) => (0, 0),
            (true, true) => (if low == 0 { 8 } else { 6 }, 3),
        }
    }
    /// The factors of its bands. `right` is for a side whose factors are places.
    fn factors(
        &self,
        bits: &mut Bits,
        head: &Head,
        right: bool,
        shared: [bool; 4],
        out: &mut Factors,
    ) {
        const WIDE: [[u32; 2]; 16] = [
            [0, 0],
            [0, 1],
            [0, 2],
            [0, 3],
            [3, 0],
            [1, 1],
            [1, 2],
            [1, 3],
            [2, 1],
            [2, 2],
            [2, 3],
            [3, 1],
            [3, 2],
            [3, 3],
            [4, 2],
            [4, 3],
        ];
        let (long, short) = self.mix(head.low);
        let long = long.min(21);
        let spots = (0..long).map(|b| (b, None));
        let spots = spots.chain((short..12).flat_map(|b| (0..3).map(move |w| (b, Some(w)))));
        let (parts, lifted) = match head.low {
            0 => {
                let [a, b] = WIDE[self.factors as usize & 15];
                let first = match (self.is_short(), self.mixed) {
                    (false, _) => 11,
                    (_, false) => 18,
                    _ => 17,
                };
                ([(first, a), (18, b), (0, 0), (0, 0)], self.lifted)
            }
            _ => self.low_parts(right),
        };
        let widths = parts
            .iter()
            .flat_map(|&(count, wide)| std::iter::repeat_n(wide, count));
        for ((band, window), wide) in spots.zip(widths.chain(std::iter::repeat(0))) {
            // The second granule can have those of the first one.
            let group = [6, 11, 16].iter().filter(|e| band >= **e).count();
            if window.is_none() && !self.is_short() && shared[group] {
                continue;
            }
            let own = bits.take(wide) as u8;
            let none = match head.low {
                0 => own >= 7,
                _ => wide > 0 && u32::from(own) == (1 << wide) - 1,
            };
            match window {
                None => (out.long[band], out.no_long[band]) = (own, none),
                Some(w) => (out.short[band][w], out.no_short[band][w]) = (own, none),
            }
        }
        out.lifted = lifted && !self.is_short();
    }
    /// How many factors have how many bits, at the lower rates.
    fn low_parts(&self, right: bool) -> ([(usize, u32); 4], bool) {
        let own = self.factors;
        let (wide, rows, lifted): ([u32; 4], [[usize; 4]; 3], bool) = if right {
            let own = own >> 1;
            match own {
                0..180 => (
                    [own / 36, own % 36 / 6, own % 6, 0],
                    [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
                    false,
                ),
                180..244 => {
                    let own = own - 180;
                    (
                        [own >> 4, own >> 2 & 3, own & 3, 0],
                        [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
                        false,
                    )
                }
                _ => (
                    [(own - 244) / 3, (own - 244) % 3, 0, 0],
                    [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
                    false,
                ),
            }
        } else {
            match own {
                0..400 => (
                    [(own >> 4) / 5, (own >> 4) % 5, own >> 2 & 3, own & 3],
                    [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
                    false,
                ),
                400..500 => {
                    let own = own - 400;
                    (
                        [(own >> 2) / 5, (own >> 2) % 5, own & 3, 0],
                        [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
                        false,
                    )
                }
                _ => (
                    [(own - 500) / 3, (own - 500) % 3, 0, 0],
                    [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
                    true,
                ),
            }
        };
        let row = rows[usize::from(self.is_short()) + usize::from(self.mixed)];
        (std::array::from_fn(|n| (row[n], wide[n])), lifted)
    }
    /// Its lines in the order they are packed in. False if they make no sense.
    fn lines(
        &self,
        bits: &mut Bits,
        end: usize,
        (low, bands): (usize, &Bands),
        factors: &Factors,
        out: &mut Lines,
    ) -> bool {
        let all = tables();
        let pairs = self.pairs * 2;
        if pairs > LINES || bits.at > end {
            return false;
        }
        let mut whole = [0i32; LINES];
        let mut at = 0;
        while at < pairs {
            let part = self.turns.iter().filter(|t| at >= **t).count();
            let stop = [self.turns[0], self.turns[1], LINES][part].min(pairs);
            let Some((code, side, more)) = &all.codes[self.codes[part]] else {
                // Nothing but zeros has no code. Two numbers stand for none at all.
                if self.codes[part] != 0 {
                    return false;
                }
                at = stop;
                continue;
            };
            while at < stop {
                let both = code.next(bits);
                for (n, mut x) in [both / side, both % side].into_iter().enumerate() {
                    if x == 15 && *more > 0 {
                        x += bits.take(*more) as usize;
                    }
                    let down = x > 0 && bits.flag();
                    whole[at + n] = if down { -(x as i32) } else { x as i32 };
                }
                at += 2;
                if bits.at > end {
                    return false;
                }
            }
        }
        let quads = &all.quads[usize::from(self.quads)];
        while at + 4 <= LINES && bits.at < end {
            let own = quads.next(bits);
            let four = [8, 4, 2, 1].map(|bit| match own & bit != 0 {
                true if bits.flag() => -1,
                true => 1,
                false => 0,
            });
            if bits.at > end {
                // It was only there to fill up.
                break;
            }
            whole[at..at + 4].copy_from_slice(&four);
            at += 4;
        }
        // In quarters of a doubling.
        let step = if self.coarse { 4 } else { 2 };
        let gain = self.gain as i32 - 210;
        let scale = |to: &mut [f32], from: &[i32], power: i32| {
            let times = (f64::from(power) / 4.).exp2() as f32;
            for (y, x) in to.iter_mut().zip(from) {
                let own = all.powers[x.unsigned_abs() as usize] * times;
                *y = if *x < 0 { -own } else { own };
            }
        };
        const MORE: [u8; 22] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
        ];
        let (long, short) = self.mix(low);
        for (band, more) in MORE.iter().enumerate().take(long) {
            let on = bands.long[band]..bands.long[band + 1];
            let more = if factors.lifted { *more } else { 0 };
            let power = gain - step * i32::from(factors.long[band] + more);
            scale(&mut out[on.clone()], &whole[on], power);
        }
        for band in short..13 {
            let (from, to) = (bands.short[band], bands.short[band + 1]);
            for (w, soft) in self.window.iter().enumerate() {
                let on = 3 * from + w * (to - from);
                let on = on..on + to - from;
                let factor = i32::from(factors.short[band][w]);
                let power = gain - 8 * *soft as i32 - step * factor;
                scale(&mut out[on.clone()], &whole[on], power);
            }
        }
        true
    }
}
/// Gives both sides their own lines, where they are packed as one.
fn join(lines: &mut [Lines; 2], head: &Head, right: &Side, bands: &Bands, factors: &Factors) {
    let [a, b] = lines;
    // Sum and difference, or a part of the one side for each.
    let set = |a: &mut Lines, b: &mut Lines, on: Range<usize>, parts: Option<[f32; 2]>| {
        const HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;
        for (a, b) in a[on.clone()].iter_mut().zip(&mut b[on]) {
            (*a, *b) = match parts {
                Some([left, right]) => (*a * left, *a * right),
                None if head.middle => ((*a + *b) * HALF, (*a - *b) * HALF),
                None => (*a, *b),
            };
        }
    };
    if !head.places {
        return set(a, b, 0..LINES, None);
    }
    let parts = |own: u8, none: bool| {
        let place = f64::from(own);
        let parts = match head.low {
            _ if none => return None,
            0 if own == 6 => [1., 0.],
            0 => {
                let ratio = (place * PI / 12.).tan();
                [ratio / (1. + ratio), 1. / (1. + ratio)]
            }
            _ => {
                let step = if right.factors & 1 == 1 { 0.5 } else { 0.25 };
                let less = (-step * (place / 2.).ceil()).exp2();
                if own % 2 == 1 { [less, 1.] } else { [1., less] }
            }
        };
        Some(parts.map(|p| p as f32))
    };
    // From the top down, for as long as the other side has nothing there. The uppermost
    // band has the place of the one below it.
    let (long, short) = right.mix(head.low);
    let mut bare = true;
    for window in 0..3 {
        let mut open = true;
        for band in (short..13).rev() {
            let (from, to) = (bands.short[band], bands.short[band + 1]);
            let on = 3 * from + window * (to - from);
            let on = on..on + to - from;
            open &= b[on.clone()].iter().all(|x| *x == 0.);
            let own = band.min(11);
            let own = (factors.short[own][window], factors.no_short[own][window]);
            set(a, b, on, parts(own.0, own.1).filter(|_| open));
        }
        bare &= open;
    }
    for band in (0..long).rev() {
        let on = bands.long[band]..bands.long[band + 1];
        bare &= b[on.clone()].iter().all(|x| *x == 0.);
        let own = band.min(20);
        let own = parts(factors.long[own], factors.no_long[own]);
        set(a, b, on, own.filter(|_| bare));
    }
}
impl Past {
    /// Turns the lines of a granule into audio.
    fn sound(
        &mut self,
        lines: &mut Lines,
        side: &Side,
        (low, bands): (usize, &Bands),
        out: &mut Vec<f32>,
    ) {
        let all = tables();
        let (long, short) = side.mix(low);
        // Those of short blocks lie window by window.
        let old = *lines;
        for band in short..13 {
            let (from, to) = (bands.short[band], bands.short[band + 1]);
            for n in 0..3 * (to - from) {
                let (window, line) = (n / (to - from), n % (to - from));
                lines[3 * (from + line) + window] = old[3 * from + n];
            }
        }
        // So many of the 32 parts are of long blocks.
        let calm = bands.long[long] / 18;
        for edge in (1..calm).map(|n| n * 18) {
            for (n, [own, other]) in all.alias.iter().enumerate() {
                let (up, down) = (lines[edge - 1 - n], lines[edge + n]);
                lines[edge - 1 - n] = up * own - down * other;
                lines[edge + n] = down * own + up * other;
            }
        }
        let mut time = [[0f32; 32]; 18];
        for (part, own) in lines.as_chunks::<18>().0.iter().enumerate() {
            let form = if part < calm && side.is_short() {
                0
            } else {
                side.form as usize
            };
            let mut wave = [0f32; 36];
            let window = &all.windows[form];
            if own.iter().all(|x| *x == 0.) {
                // Nothing comes of it.
            } else if form == 2 {
                for (n, turn) in (0..36).map(|n| (n, &all.short[n % 12])) {
                    let sum = (0..6).map(|k| own[3 * k + n / 12] * turn[k]).sum::<f32>();
                    wave[6 + 6 * (n / 12) + n % 12] += sum * window[n % 12];
                }
            } else {
                for ((y, turn), soft) in wave.iter_mut().zip(&all.long).zip(window) {
                    let sum = own.iter().zip(turn).map(|(x, t)| x * t).sum::<f32>();
                    *y = sum * soft;
                }
            }
            for (n, time) in time.iter_mut().enumerate() {
                let x = wave[n] + self.over[part][n];
                self.over[part][n] = wave[18 + n];
                // Every second part lies upside down.
                time[part] = if part % 2 == 1 && n % 2 == 1 { -x } else { x };
            }
        }
        for time in &time {
            self.at = (self.at + 1024 - 64) % 1024;
            for (y, turn) in self.turns[self.at..][..64].iter_mut().zip(&all.turn) {
                *y = time.iter().zip(turn).map(|(x, t)| x * t).sum();
            }
            for n in 0..32 {
                let own = (0..8).map(|k| {
                    let past = |by: usize| self.turns[(self.at + 128 * k + by) % 1024];
                    past(n) * all.window[64 * k + n] + past(96 + n) * all.window[64 * k + 32 + n]
                });
                out.push(own.sum());
            }
        }
    }
}
impl<R: Read + Seek> Unpacks for Mp3<R> {
    fn form(&self) -> &Form {
        &self.form
    }
    fn next(&mut self, out: &mut Vec<f32>) -> Result<bool> {
        if self.left == 0 {
            return Ok(false);
        }
        let mut next = self.frames.next()?;
        if std::mem::take(&mut self.told) {
            next = self.frames.next()?;
        }
        let sides = match next {
            Some((head, bytes)) => self.unpack(&head, &bytes),
            None if self.left > LATE => return Err("the MP3 file ends too early".into()),
            None => {
                // What is still on its way through the bands.
                let bands = &tables().bands[0];
                let own = self.past.iter_mut().map(|past| {
                    let mut out = Vec::with_capacity(LINES);
                    past.sound(&mut [0.; LINES], &Side::default(), (0, bands), &mut out);
                    out
                });
                own.collect()
            }
        };
        let long = sides[0].len() as u64;
        let from = self.skip.min(long);
        let count = (long - from).min(self.left);
        self.skip -= from;
        self.left -= count;
        for n in from as usize..(from + count) as usize {
            out.extend(sides.iter().map(|side| side[n]));
        }
        Ok(true)
    }
}
/// What a first frame without audio tells.
struct Notes {
    /// Frames of audio that the encoder put ahead and behind.
    room: Option<[u64; 2]>,
}
impl Notes {
    fn read(head: &Head, bytes: &[u8]) -> Option<Self> {
        let other = bytes.get(36..40) == Some(b"VBRI");
        // Most leave a checksum out of the count.
        let tag = |from: usize| {
            let own = bytes.get(from + head.side()..)?;
            (own.starts_with(b"Xing") || own.starts_with(b"Info")).then_some(own)
        };
        let Some(own) = tag(4).or(tag(head.start())) else {
            return other.then_some(Self { room: None });
        };
        let flags = own.get(7).copied().unwrap_or(0);
        let sizes = [4, 4, 100, 4];
        let sizes = sizes
            .iter()
            .enumerate()
            .filter(|(n, _)| flags >> n & 1 == 1);
        let maker = own.get(8 + sizes.map(|s| s.1).sum::<usize>()..);
        // These are known to tell it, at the same place.
        let known = [&b"LAME"[..], b"L3.9", b"Lavf", b"Lavc"];
        let maker = maker.filter(|m| known.iter().any(|k| m.starts_with(k)));
        let room = maker.and_then(|m| m.get(21..24)).map(|b| {
            let [a, b, c] = [0, 1, 2].map(|n| u64::from(b[n]));
            [a << 4 | b >> 4, (b & 15) << 8 | c]
        });
        let room = room.filter(|r| *r != [0; 2]);
        Some(Self { room })
    }
}
