//! The session file, straight from its bytes.
use std::rc::Rc;

pub const ORIGIN: i64 = 1_000_000_000_000;
pub const QUARTER: f64 = 960_000.;
pub const MUSICAL: u64 = 1 << 62;
pub type Span = (usize, usize);
/// Places in a recording and decibels there. Clips share them.
pub type Points = Rc<[(u64, f64)]>;

pub struct Source {
    pub d: Vec<u8>,
    pub top: Vec<(u16, Span)>,
    pub rate: u32,
    /// Tick, seconds until there and seconds of a quarter from there on.
    pub tempo: Vec<(i64, f64, f64)>,
}
pub struct Clip {
    pub offset: i64,
    pub length: i64,
    pub media: usize,
    /// Places in the recording and decibels there, if it has clip gain.
    pub gain: Points,
}
impl Clip {
    /// The level the clip gain gives a place in the recording.
    pub fn level(&self, at: u64) -> f64 {
        let next = self.gain.partition_point(|p| p.0 <= at);
        let db = match (
            next.checked_sub(1).map(|n| self.gain[n]),
            self.gain.get(next),
        ) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (at - a.0) as f64 / (b.0 - a.0) as f64,
            (Some(p), None) => p.1,
            (None, Some(p)) => p.1,
            (None, None) => 0.,
        };
        10f64.powf(db / 20.)
    }
}

pub fn blocks(d: &[u8], (mut at, end): Span) -> Vec<(u16, Span)> {
    let mut out = Vec::new();
    while at < end {
        if d[at] == 0x5a && at + 9 <= end {
            let size = u32::from_le_bytes(d[at + 3..at + 7].try_into().unwrap()) as usize;
            if d[at + 2] == 0 && size >= 2 && at + 7 + size <= end {
                let kind = u16::from_le_bytes([d[at + 7], d[at + 8]]);
                out.push((kind, (at + 9, at + 7 + size)));
                at += 7 + size;
                continue;
            }
        }
        at += 1;
    }
    out
}
impl Source {
    pub fn new(raw: &[u8]) -> Self {
        // The key of each page is a multiple of a step that depends on the seed.
        let step = (0..=255u8)
            .find(|s| s.wrapping_mul(11).wrapping_add(raw[19]) == 0)
            .unwrap();
        let mut d = raw.to_vec();
        for (page, bytes) in d.chunks_mut(4096).enumerate() {
            bytes
                .iter_mut()
                .for_each(|b| *b ^= step.wrapping_mul(page as u8));
        }
        let top = blocks(&d, (20, d.len()));
        let mut out = Self {
            d,
            top,
            rate: 0,
            tempo: vec![],
        };
        out.rate = out.u32(out.top(0x1028).unwrap().0 + 2);
        if let Some((a, z)) = out.top(0x2028) {
            for at in (a..z).filter(|&n| out.d[n..z].starts_with(b"TMS\x01\0")) {
                let tick = out.u64(at + 19) as i64 - ORIGIN;
                let quarter = 60. / f64::from_bits(out.u64(at + 29));
                let seconds = out
                    .tempo
                    .last()
                    .map_or(0., |&(from, s, q)| s + (tick - from) as f64 / QUARTER * q);
                // Whatever comes first also rules everything ahead of it.
                let first = out.tempo.is_empty();
                out.tempo
                    .push((if first { 0 } else { tick }, seconds, quarter));
            }
        }
        out
    }
    pub fn top(&self, kind: u16) -> Option<Span> {
        self.top.iter().find(|b| b.0 == kind).map(|b| b.1)
    }
    pub fn kids(&self, span: Span, kind: u16) -> Vec<Span> {
        let all = blocks(&self.d, span).into_iter();
        all.filter(|b| b.0 == kind).map(|b| b.1).collect()
    }
    pub fn rows(&self, outer: u16, inner: u16) -> Vec<Span> {
        self.top(outer)
            .map_or(vec![], |span| self.kids(span, inner))
    }
    fn word<const N: usize>(&self, at: usize) -> [u8; N] {
        self.d[at..at + N].try_into().unwrap()
    }
    pub fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes(self.word(at))
    }
    pub fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes(self.word(at))
    }
    pub fn i32(&self, at: usize) -> i32 {
        self.u32(at) as i32
    }
    pub fn u64(&self, at: usize) -> u64 {
        u64::from_le_bytes(self.word(at))
    }
    /// A text and the position behind it.
    pub fn text(&self, at: usize) -> (String, usize) {
        let end = at + 4 + self.u32(at) as usize;
        (String::from_utf8_lossy(&self.d[at + 4..end]).into(), end)
    }
    pub fn little(&self, at: usize, size: usize) -> i64 {
        let bytes = self.d[at..at + size].iter().rev();
        bytes.fold(0, |n, &b| n << 8 | i64::from(b))
    }
    pub fn clip(&self, span: Span) -> Clip {
        let core = self.kids(span, 0x2628)[0];
        let (_, at) = self.text(core.0);
        let (a, b) = (self.d[at + 1] >> 4, self.d[at + 2] >> 4);
        let (a, b) = (usize::from(a), usize::from(b));
        Clip {
            offset: self.little(at + 5, a),
            length: self.little(at + 5 + a, b),
            media: self.u32(core.1) as usize,
            gain: Rc::default(),
        }
    }
    /// Every entry of the list of clip gain. Later places count from the first.
    /// Nothing is read or made room for before the counts fit in the list.
    pub fn gains(&self) -> Result<Vec<Points>, &'static str> {
        let Some((a, z)) = self.top(0x2637) else {
            return Ok(vec![]);
        };
        // One point takes 30 bytes with all that is ahead of it, others eight.
        if z < a + 4 || self.u32(a) as usize > (z - a - 4) / 30 {
            return Err("more gains than fit");
        }
        let db = |at: usize| f64::from(f32::from_bits(self.u32(at)));
        let mut at = a + 4;
        let mut rows = Vec::new();
        for _ in 0..self.u32(a) {
            if at + 30 > z {
                return Err("a gain is cut off");
            }
            let (size, points) = (self.u32(at + 4) as usize, self.u32(at + 10) as usize);
            if points == 0 || size != 14 + 8 * points || at + 8 + size > z {
                return Err("a gain of another length");
            }
            let first = self.u64(at + 18);
            let mut row = vec![(first, db(at + 26))];
            for n in 1..points {
                let p = at + 22 + 8 * n;
                let place = first.checked_add(self.u32(p).into());
                row.push((place.ok_or("a gain behind all places")?, db(p + 4)));
            }
            at += 8 + size;
            rows.push(Rc::from(row));
        }
        if at != z {
            return Err("more behind the gains");
        }
        Ok(rows)
    }
    /// The number of a gain lies ahead of one byte, of two, or of an identity and
    /// two, 29 bytes behind what is ahead of it.
    fn gain(&self, core: Span, gains: &[Points]) -> Points {
        if gains.is_empty() {
            return Rc::default();
        }
        let from = match self.kids(core, 0x2636).last() {
            Some(inner) => inner.1,
            None => {
                let (_, at) = self.text(core.0);
                let sizes = self.d[at + 1..at + 5].iter();
                at + 9
                    + sizes
                        .map(|w| usize::from((w >> 4) + (w & 15)))
                        .sum::<usize>()
            }
        };
        // Some generated records end ahead of it. Real ones are checked by `read_back`.
        if core.1 < from + 33 {
            return Rc::default();
        }
        assert!([34, 35, 51].contains(&(core.1 - from)));
        match self.u32(from + 29) {
            u32::MAX => Rc::default(),
            // One that is not there is named, and plays as it is.
            n => gains.get(n as usize).cloned().unwrap_or_default(),
        }
    }
    /// All clips of audio. Those of notes have no gain, and another end.
    pub fn sounds(&self) -> Vec<Clip> {
        let gains = self.gains().unwrap();
        let sound = |span| Clip {
            gain: self.gain(self.kids(span, 0x2628)[0], &gains),
            ..self.clip(span)
        };
        let rows = self.rows(0x262a, 0x2629);
        rows.into_iter().map(sound).collect()
    }
    /// Samples from the start of the session, before any rounding.
    pub fn frame(&self, raw: u64) -> f64 {
        if raw & MUSICAL == 0 {
            return raw as f64;
        }
        let tick = (raw & !MUSICAL) as i64 - ORIGIN;
        let past = self.tempo.iter().rfind(|t| t.0 <= tick);
        // Without a tempo a session runs at 120 beats per minute.
        let first = self.tempo.first().copied().unwrap_or((0, 0., 0.5));
        let (from, seconds, quarter) = past.copied().unwrap_or(first);
        (seconds + (tick - from) as f64 / QUARTER * quarter) * f64::from(self.rate)
    }
    pub fn recordings(&self) -> Vec<String> {
        let (a, _) = self.kids(self.top(0x1004).unwrap(), 0x103a)[0];
        let mut at = a + 4;
        let mut out = Vec::new();
        for _ in 0..self.u32(a) {
            let kind = self.d[at];
            let (name, end) = self.text(at + 5);
            at = end + 4;
            if kind == 2 {
                out.push(name);
            }
        }
        out
    }
    /// Tick, number and value of every controller, chunk by chunk.
    pub fn controls(&self) -> Vec<Vec<(i64, i64, i64)>> {
        let Some((a, _)) = self.top(0x2000) else {
            return vec![];
        };
        let mut at = a + 4;
        let chunk = |_| {
            let end = at + 12 + self.u32(at + 8) as usize;
            let lists = (at..end - 30).filter(|n| self.d[*n..].starts_with(b"MdCDS"));
            let rows = lists.flat_map(|list| {
                let number = self.u32(list + 22).into();
                (0..self.u32(list + 36) as usize).map(move |n| {
                    let row = list + 40 + 12 * n;
                    let tick = (self.u64(row) & !MUSICAL) as i64 - ORIGIN;
                    (tick, number, self.u32(row + 8).into())
                })
            });
            let rows = rows.collect();
            at = end;
            rows
        };
        (0..self.u32(a)).map(chunk).collect()
    }
    /// Tick, length, key and velocity of every note, chunk by chunk.
    pub fn notes(&self) -> Vec<Vec<(i64, i64, u8, u8)>> {
        let Some((a, _)) = self.top(0x2000) else {
            return vec![];
        };
        let mut at = a + 4;
        let mut out = Vec::new();
        for _ in 0..self.u32(a) {
            let size = self.u32(at + 8) as usize;
            let first = at + 12 + 15;
            let row = |n: usize| {
                let r = first + 35 * n;
                let tick = (self.u64(r) & !MUSICAL) as i64 - ORIGIN;
                let length = (self.u64(r + 9) & !MUSICAL) as i64;
                (tick, length, self.d[r + 8], self.d[r + 17])
            };
            out.push((0..self.u32(first - 4) as usize).map(row).collect());
            at += 12 + size;
        }
        out
    }
}
