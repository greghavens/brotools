//! The digest of RFC 1321, by which a FLAC file knows whether its audio is whole. It is no
//! protection against anyone.
pub struct Md5 {
    state: [u32; 4],
    held: Vec<u8>,
    bytes: u64,
}
const TURNS: [[u32; 4]; 4] = [
    [7, 12, 17, 22],
    [5, 9, 14, 20],
    [4, 11, 16, 23],
    [6, 10, 15, 21],
];

impl Default for Md5 {
    fn default() -> Self {
        Self {
            state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476],
            held: Vec::with_capacity(64),
            bytes: 0,
        }
    }
}
impl Md5 {
    pub fn update(&mut self, mut bytes: &[u8]) {
        self.bytes += bytes.len() as u64;
        if !self.held.is_empty() {
            let some = bytes.len().min(64 - self.held.len());
            self.held.extend_from_slice(&bytes[..some]);
            bytes = &bytes[some..];
            if self.held.len() < 64 {
                return;
            }
            let held = std::mem::take(&mut self.held);
            self.blocks(&held);
        }
        let whole = bytes.len() / 64 * 64;
        self.blocks(&bytes[..whole]);
        self.held.extend_from_slice(&bytes[whole..]);
    }
    fn blocks(&mut self, bytes: &[u8]) {
        for block in bytes.chunks_exact(64) {
            let mut words = [0; 16];
            for (word, b) in words.iter_mut().zip(block.chunks_exact(4)) {
                *word = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
            let [mut a, mut b, mut c, mut d] = self.state;
            for n in 0..64 {
                let (mix, word) = match n / 16 {
                    0 => ((b & c) | (!b & d), n),
                    1 => ((d & b) | (!d & c), (5 * n + 1) % 16),
                    2 => (b ^ c ^ d, (3 * n + 5) % 16),
                    _ => (c ^ (b | !d), 7 * n % 16),
                };
                let sum = a
                    .wrapping_add(mix)
                    .wrapping_add(sines()[n])
                    .wrapping_add(words[word]);
                let turned = sum.rotate_left(TURNS[n / 16][n % 4]);
                (a, d, c, b) = (d, c, b, b.wrapping_add(turned));
            }
            for (old, new) in self.state.iter_mut().zip([a, b, c, d]) {
                *old = old.wrapping_add(new);
            }
        }
    }
    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.bytes.wrapping_mul(8);
        let room = (119 - self.bytes as usize % 64) % 64 + 1;
        let mut end = vec![0; room];
        end[0] = 0x80;
        end.extend(bits.to_le_bytes());
        self.update(&end);
        let mut out = [0; 16];
        for (to, word) in out.chunks_exact_mut(4).zip(self.state) {
            to.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
}
/// The whole part of 2^32 times the sine of each number from 1 on.
fn sines() -> &'static [u32; 64] {
    static ALL: std::sync::OnceLock<[u32; 64]> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        std::array::from_fn(|n| ((n as f64 + 1.).sin().abs() * 4_294_967_296.) as u32)
    })
}
