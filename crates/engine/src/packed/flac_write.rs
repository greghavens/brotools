//! Writing FLAC, after RFC 9639: mid and side where that is shorter, linear prediction of up
//! to eight places, and what is left in Rice codes.
use super::{
    flac::{eight, sixteen},
    md5::Md5,
    *,
};

const BLOCK: usize = 4096;
/// How many places back the audio is foretold from, and the bits of each factor.
const ORDER: usize = 8;
const FINE: u32 = 14;
/// Every part of a block has a code of its own. There are at most two to this of them.
const PARTS: u32 = 6;

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    held: u64,
    count: u32,
}
impl Bits {
    /// At most 32 of them.
    fn put(&mut self, x: u64, count: u32) {
        self.held = (self.held << count) | (x & ((1 << count) - 1));
        self.count += count;
        while self.count >= 8 {
            self.count -= 8;
            self.out.push((self.held >> self.count) as u8);
        }
        self.held &= (1 << self.count) - 1;
    }
    fn align(&mut self) {
        if self.count > 0 {
            self.put(0, 8 - self.count);
        }
    }
    fn rice(&mut self, x: i64, low: u32) {
        let all = folded(x);
        let mut high = all >> low;
        while high >= 32 {
            self.put(0, 32);
            high -= 32;
        }
        self.put(1, high as u32 + 1);
        self.put(all, low);
    }
}
/// Without a sign, which goes into the last bit.
fn folded(x: i64) -> u64 {
    ((x << 1) ^ (x >> 63)) as u64
}
/// How a side of a block is written, and how many bits that takes.
struct Way {
    bits: u64,
    order: usize,
    /// The factors of a prediction of its own, and their shift.
    taps: Option<(Vec<i64>, u32)>,
    left: Vec<i64>,
    /// The code of each part, whose count is a power of two.
    lows: Vec<u32>,
}
/// The best codes for what is left, and how many bits that takes.
fn codes(left: &[i64], long: usize, order: usize) -> (u64, Vec<u32>) {
    let mut best = (u64::MAX, vec![]);
    for parts in 0..=PARTS {
        let each = long >> parts;
        if !long.is_multiple_of(1 << parts) || each <= order {
            break;
        }
        let (mut bits, mut lows, mut from) = (6, vec![], 0);
        for part in 0..1usize << parts {
            let to = (part + 1) * each - order;
            let own = &left[from..to];
            from = to;
            let sum = own.iter().map(|x| folded(*x)).sum::<u64>();
            // Near the one that is shortest for numbers that fall off evenly.
            let near = (sum / own.len() as u64).checked_ilog2().unwrap_or(0);
            let cost = |low: u32| {
                let high = own.iter().map(|x| folded(*x) >> low).sum::<u64>();
                high + own.len() as u64 * u64::from(low + 1)
            };
            let tried = near.saturating_sub(1)..=(near + 1).min(30);
            let (cost, low) = tried.map(|low| (cost(low), low)).min().unwrap_or((0, 0));
            bits += cost + 5;
            lows.push(low);
        }
        if bits < best.0 {
            best = (bits, lows);
        }
    }
    best
}
fn foretold(x: &[i64], taps: &[i64], shift: u32) -> Vec<i64> {
    let order = taps.len();
    let left = (order..x.len()).map(|n| {
        let past = x[n - order..n].iter().rev();
        x[n] - (past.zip(taps).map(|(x, t)| x * t).sum::<i64>() >> shift)
    });
    left.collect()
}
/// Factors that foretell a block from its own past, for each number of places.
fn predictions(x: &[i64]) -> Vec<Vec<f64>> {
    let long = x.len() as f64;
    // Softer at both ends, so that the edges of the block do not count.
    let soft = |n: usize| {
        let edge = (n as f64 + 0.5).min(long - n as f64 - 0.5) / (long * 0.25);
        0.5 - 0.5 * (std::f64::consts::PI * edge.min(1.)).cos()
    };
    let soft = x.iter().enumerate().map(|(n, x)| *x as f64 * soft(n));
    let soft = soft.collect::<Vec<_>>();
    let like = |by: usize| {
        let pairs = soft[by..].iter().zip(&soft);
        pairs.map(|(a, b)| a * b).sum::<f64>()
    };
    let like = (0..=ORDER).map(like).collect::<Vec<_>>();
    let (mut taps, mut error, mut out) = (Vec::<f64>::new(), like[0], vec![]);
    for order in 1..=ORDER {
        if error <= like[0] * 1e-12 {
            break;
        }
        let past = taps.iter().enumerate();
        let past = past.map(|(n, t)| t * like[order - 1 - n]).sum::<f64>();
        let turn = (like[order] - past) / error;
        let old = taps.clone();
        for (t, o) in taps.iter_mut().zip(old.iter().rev()) {
            *t -= turn * o;
        }
        taps.push(turn);
        error *= 1. - turn * turn;
        out.push(taps.clone());
    }
    out
}
/// These factors in whole numbers, and by how many bits they are too large.
fn whole(taps: &[f64]) -> Option<(Vec<i64>, u32)> {
    let most = taps.iter().fold(0f64, |m, t| m.max(t.abs()));
    if !most.is_finite() || most == 0. {
        return None;
    }
    let shift = FINE as i32 - 1 - (most.log2().floor() as i32 + 1);
    let shift = shift.clamp(0, 15);
    let (low, high) = (-(1i64 << (FINE - 1)), (1i64 << (FINE - 1)) - 1);
    let mut rest = 0.;
    let taps = taps.iter().map(|t| {
        // What rounding takes from one goes to the next.
        rest += t * f64::from(1 << shift);
        let own = (rest.round() as i64).clamp(low, high);
        rest -= own as f64;
        own
    });
    Some((taps.collect(), shift as u32))
}
fn best(x: &[i64], depth: u32) -> Way {
    let depth = u64::from(depth);
    if x.iter().all(|y| *y == x[0]) {
        return Way {
            bits: 8 + depth,
            order: 0,
            taps: None,
            left: vec![],
            lows: vec![],
        };
    }
    let mut out = Way {
        bits: 8 + depth * x.len() as u64,
        order: 0,
        taps: None,
        left: vec![],
        lows: vec![],
    };
    let mut left = x.to_vec();
    for order in 0..=4.min(x.len() - 1) {
        if order > 0 {
            left = left.windows(2).map(|w| w[1] - w[0]).collect();
        }
        let (bits, lows) = codes(&left, x.len(), order);
        let bits = bits.saturating_add(8 + order as u64 * depth);
        if bits < out.bits {
            out = Way {
                bits,
                order,
                taps: None,
                left: left.clone(),
                lows,
            };
        }
    }
    if x.len() <= ORDER * 4 {
        return out;
    }
    for taps in predictions(x).iter().skip(1) {
        let Some((taps, shift)) = whole(taps) else {
            continue;
        };
        let order = taps.len();
        let left = foretold(x, &taps, shift);
        // Others read these as 32 bits.
        if left.iter().any(|x| x.abs() >= 1 << 31) {
            continue;
        }
        let (bits, lows) = codes(&left, x.len(), order);
        let head = 8 + 9 + order as u64 * (depth + u64::from(FINE));
        let bits = bits.saturating_add(head);
        if bits < out.bits {
            out = Way {
                bits,
                order,
                taps: Some((taps, shift)),
                left,
                lows,
            };
        }
    }
    out
}
fn put_side(bits: &mut Bits, x: &[i64], depth: u32, way: &Way) {
    if way.lows.is_empty() {
        let same = x.iter().all(|y| *y == x[0]);
        bits.put(if same { 0 } else { 2 }, 8);
        for x in if same { &x[..1] } else { x } {
            bits.put(*x as u64, depth);
        }
        return;
    }
    let order = way.order as u64;
    let kind = if way.taps.is_some() { 31 } else { 8 };
    bits.put((kind + order) << 1, 8);
    for x in &x[..way.order] {
        bits.put(*x as u64, depth);
    }
    if let Some((taps, shift)) = &way.taps {
        bits.put(u64::from(FINE - 1), 4);
        bits.put(u64::from(*shift), 5);
        for t in taps {
            bits.put(*t as u64, FINE);
        }
    }
    // A fifth bit for each code only if one of them needs it.
    let wide = if way.lows.iter().all(|l| *l < 15) {
        4
    } else {
        5
    };
    bits.put(wide - 4, 2);
    bits.put(u64::from(way.lows.len().ilog2()), 4);
    let each = x.len() / way.lows.len();
    let mut from = 0;
    for (part, low) in way.lows.iter().enumerate() {
        let to = (part + 1) * each - way.order;
        bits.put(u64::from(*low), wide as u32);
        way.left[from..to].iter().for_each(|x| bits.rice(*x, *low));
        from = to;
    }
}
/// Writes a FLAC file of 16 or 24 bits, with one to eight channels.
pub struct FlacTake<W: Write + Seek> {
    out: W,
    channels: usize,
    rate: u32,
    depth: Depth,
    held: Vec<i32>,
    frames: u64,
    blocks: u64,
    /// The bytes of the shortest block and of the longest one.
    sizes: [u32; 2],
    sum: Md5,
}
impl<W: Write + Seek> FlacTake<W> {
    pub fn new(mut out: W, channels: u16, rate: u32, depth: Depth, title: &str) -> Result<Self> {
        if !(1..=8).contains(&channels) || !(1..1 << 20).contains(&rate) || depth == Depth::Float {
            return Err("a FLAC file holds one to eight channels in 16 or 24 bits".into());
        }
        let mut head = b"fLaC".to_vec();
        // What the audio is like is known at the end.
        head.extend([0, 0, 0, 34]);
        head.extend([0; 34]);
        let text = format!("TITLE={title}");
        let maker = b"Bro Tools";
        let size = |n: usize| (n as u32).to_le_bytes();
        let mut own = [&size(maker.len())[..], maker, &size(1)].concat();
        own.extend([&size(text.len())[..], text.as_bytes()].concat());
        head.extend((0x8400_0000 | u32::try_from(own.len())?).to_be_bytes());
        head.extend(own);
        out.write_all(&head)?;
        Ok(Self {
            out,
            channels: channels.into(),
            rate,
            depth,
            held: Vec::with_capacity(BLOCK * usize::from(channels)),
            frames: 0,
            blocks: 0,
            sizes: [u32::MAX, 0],
            sum: Md5::default(),
        })
    }
    pub fn write_sample(&mut self, x: f32) -> Result<()> {
        self.held
            .push(self.depth.whole(x).ok_or("no whole number")?);
        if self.held.len() == BLOCK * self.channels {
            self.block()?;
        }
        Ok(())
    }
    fn block(&mut self) -> Result<()> {
        let long = self.held.len() / self.channels;
        if !self.held.len().is_multiple_of(self.channels) {
            return Err("the last frame is not complete".into());
        }
        if long == 0 {
            return Ok(());
        }
        let size = self.depth.bytes() as usize;
        let raw = self
            .held
            .iter()
            .flat_map(|x| x.to_le_bytes().into_iter().take(size));
        self.sum.update(&raw.collect::<Vec<_>>());
        let depth = size as u32 * 8;
        let side = |n: usize| {
            let own = self.held.iter().skip(n).step_by(self.channels);
            own.map(|x| i64::from(*x)).collect::<Vec<_>>()
        };
        let mut sides = (0..self.channels).map(side).collect::<Vec<_>>();
        let mut ways = sides.iter().map(|x| best(x, depth)).collect::<Vec<_>>();
        let (mut kind, mut more) = (self.channels as u64 - 1, [0, 0]);
        if let [left, right] = &sides[..] {
            let pairs = || left.iter().zip(right);
            let middle = pairs().map(|(l, r)| (l + r) >> 1).collect::<Vec<_>>();
            let apart = pairs().map(|(l, r)| l - r).collect::<Vec<_>>();
            let both = [best(&middle, depth), best(&apart, depth + 1)];
            let bits = [&ways[0], &ways[1], &both[0], &both[1]].map(|w| w.bits);
            let all = [
                bits[0] + bits[1],
                bits[0] + bits[3],
                bits[3] + bits[1],
                bits[2] + bits[3],
            ];
            let least = (0..4).min_by_key(|n| all[*n]).unwrap_or(0);
            let [middle_way, apart_way] = both;
            match least {
                1 => (sides[1], ways[1], more) = (apart, apart_way, [0, 1]),
                2 => (sides[0], ways[0], more) = (apart, apart_way, [1, 0]),
                3 => {
                    sides = vec![middle, apart];
                    ways = vec![middle_way, apart_way];
                    more = [0, 1];
                }
                _ => {}
            }
            kind = if least == 0 { 1 } else { 7 + least as u64 };
        }
        let mut bits = Bits::default();
        bits.put(0xfff8, 16);
        // Its length stands behind the number, and its rate at the beginning of the file.
        bits.put(0x70, 8);
        let wide = if depth == 16 { 4 } else { 6 };
        bits.put(kind << 4 | wide << 1, 8);
        numbered(&mut bits, self.blocks);
        bits.put(long as u64 - 1, 16);
        let sum = bits.out.iter().fold(0, |s, b| eight(s, *b));
        bits.put(sum.into(), 8);
        for ((x, way), more) in sides
            .iter()
            .zip(&ways)
            .zip(more.into_iter().chain(std::iter::repeat(0)))
        {
            put_side(&mut bits, x, depth + more, way);
        }
        bits.align();
        let sum = bits.out.iter().fold(0, |s, b| sixteen(s, *b));
        bits.put(sum.into(), 16);
        self.out.write_all(&bits.out)?;
        let size = bits.out.len() as u32;
        self.sizes = [self.sizes[0].min(size), self.sizes[1].max(size)];
        self.frames += long as u64;
        self.blocks += 1;
        self.held.clear();
        Ok(())
    }
    pub fn finalize(&mut self) -> Result<()> {
        self.block()?;
        if self.frames == 0 || self.frames >= 1 << 36 {
            return Err("this is no length for a FLAC file".into());
        }
        let mut info = Vec::with_capacity(34);
        info.extend([(BLOCK as u16).to_be_bytes(), (BLOCK as u16).to_be_bytes()].concat());
        for size in self.sizes {
            // None is told if there is no room for it.
            let size = if size < 1 << 24 { size } else { 0 };
            info.extend(&size.to_be_bytes()[1..]);
        }
        let words = u64::from(self.rate) << 44
            | (self.channels as u64 - 1) << 41
            | u64::from(self.depth.bytes() * 8 - 1) << 36
            | self.frames;
        info.extend(words.to_be_bytes());
        info.extend(std::mem::take(&mut self.sum).finish());
        self.out.seek(SeekFrom::Start(8))?;
        self.out.write_all(&info)?;
        self.out.seek(SeekFrom::End(0))?;
        Ok(self.out.flush()?)
    }
}
/// The number of a block, in the form of UTF-8.
fn numbered(bits: &mut Bits, n: u64) {
    if n < 0x80 {
        return bits.put(n, 8);
    }
    // So many bytes follow the first, with six bits each.
    let more = (1..6).find(|k| n < 1 << (6 * k + 6 - k)).unwrap_or(6);
    let first = (0xff00 >> (more + 1)) & 0xff | n >> (6 * more);
    bits.put(first, 8);
    for k in (0..more).rev() {
        bits.put(0x80 | n >> (6 * k) & 0x3f, 8);
    }
}
