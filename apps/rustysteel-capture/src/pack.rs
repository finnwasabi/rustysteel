//! Makes sound smaller while it waits for a clip, without changing a single sample: each one is guessed from those before it,
//! and only the small mistakes are kept. That is what FLAC does, with its simplest guesses, and costs next to nothing.
use crate::audio::BLOCK;

pub type Block = [[i16; 2]; BLOCK];

/// Mistakes that share the number of bits they are written with
const PART: usize = 128;
/// Samples that a guess can look back
const MOST: usize = 3;
/// First byte of a block that would not get smaller
const PLAIN: u8 = 0xff;

/// Bits from the lowest to the highest
#[derive(Default)]
struct Writer {
    out: Vec<u8>,
    held: u64,
    count: u32,
}

impl Writer {
    /// Up to 32 bits
    fn put(&mut self, value: u32, bits: u32) {
        self.held |= (value as u64) << self.count;
        self.count += bits;
        if self.count >= 32 {
            self.out.extend_from_slice(&(self.held as u32).to_le_bytes());
            self.held >>= 32;
            self.count -= 32;
        }
    }

    fn end(mut self) -> Vec<u8> {
        let left = self.count.div_ceil(8) as usize;
        self.out.extend_from_slice(&self.held.to_le_bytes()[..left]);
        self.out
    }
}

struct Reader<'a> {
    data: &'a [u8],
    held: u64,
    count: u32,
}

impl Reader<'_> {
    fn fill(&mut self) {
        while self.count <= 56 {
            let next = self.data.split_off_first().copied().unwrap_or(0);
            self.held |= (next as u64) << self.count;
            self.count += 8;
        }
    }

    fn take(&mut self, bits: u32) -> u32 {
        self.fill();
        let v = (self.held & ((1 << bits) - 1)) as u32;
        self.held >>= bits;
        self.count -= bits;
        v
    }

    /// Zeros up to the next one, which is taken too
    fn zeros(&mut self) -> u32 {
        let mut n = 0;
        while self.take(1) == 0 {
            n += 1;
            if n > 1 << 18 {
                break; // damaged, which cannot happen in memory
            }
        }
        n
    }
}

/// What the samples before say about the next one: nothing, the same, a straight line, or a curve
fn guess(x: &[i32], i: usize, order: usize) -> i32 {
    match order {
        0 => 0,
        1 => x[i - 1],
        2 => 2 * x[i - 1] - x[i - 2],
        _ => 3 * x[i - 1] - 3 * x[i - 2] + x[i - 3],
    }
}

/// A channel, and what the best guess gets wrong. The mistakes of one guess are the differences between those of the one before.
struct Guessed {
    first: [i32; MOST],
    off: [i32; BLOCK],
    order: usize,
    sum: u64,
}

fn best(x: [i32; BLOCK]) -> Guessed {
    let first = [x[0], x[1], x[2]];
    let sum = |x: &[i32; BLOCK]| x[MOST..].iter().map(|v| v.unsigned_abs()).sum::<u32>() as u64;
    let mut b = Guessed {
        first,
        off: x,
        order: 0,
        sum: sum(&x),
    };
    let mut now = x;
    for order in 1..=MOST {
        let mut next = [0; BLOCK];
        for (to, two) in next[1..].iter_mut().zip(now.windows(2)) {
            *to = two[1] - two[0];
        }
        now = next;
        let s = sum(&now);
        if s < b.sum {
            (b.off, b.order, b.sum) = (now, order, s);
        }
    }
    b
}

fn write(w: &mut Writer, g: &Guessed) {
    w.put(g.order as u32, 2);
    for v in g.first {
        w.put(v as u32 & 0x1ffff, 17);
    }
    // Small numbers of either sign become small numbers without one.
    let off = g.off.map(|e| (e << 1 ^ e >> 31) as u32);
    let mut start = MOST;
    while start < BLOCK {
        let end = (start / PART + 1) * PART;
        let part = &off[start..end];
        let low = (part.iter().sum::<u32>() / part.len() as u32 + 1).ilog2().min(20);
        w.put(low, 5);
        for e in part {
            let mut high = e >> low;
            while high >= 12 {
                w.put(0, 12);
                high -= 12;
            }
            // The zeros, the one behind them, and the low bits
            w.put((e & ((1 << low) - 1)) << (high + 1) | 1 << high, high + 1 + low);
        }
        start = end;
    }
}

fn read(r: &mut Reader, x: &mut [i32; BLOCK]) {
    let order = r.take(2) as usize;
    for v in &mut x[..MOST] {
        *v = (r.take(17) << 15) as i32 >> 15;
    }
    let mut start = MOST;
    while start < BLOCK {
        let end = (start / PART + 1) * PART;
        let low = r.take(5);
        for i in start..end {
            let e = r.zeros() << low | r.take(low);
            x[i] = guess(x, i, order) + ((e >> 1) as i32 ^ -((e & 1) as i32));
        }
        start = end;
    }
}

/// The block as bytes, or nothing at all when it is silent
pub fn pack(block: &Block) -> Vec<u8> {
    if block.iter().all(|s| *s == [0; 2]) {
        return vec![];
    }
    let left = best(block.map(|s| s[0] as i32));
    let side = best(block.map(|s| s[0] as i32 - s[1] as i32));
    let right = best(block.map(|s| s[1] as i32));
    let mut w = Writer::default();
    w.out.reserve(BLOCK * 4);
    // Both sides are often nearly the same, and then their difference takes less room than one of them.
    let (kind, one, other) = match side.sum < left.sum.max(right.sum) {
        true if left.sum <= right.sum => (1, &left, &side),
        true => (2, &right, &side),
        false => (0, &left, &right),
    };
    w.put(kind, 8);
    write(&mut w, one);
    write(&mut w, other);
    let out = w.end();
    if out.len() <= BLOCK * 4 {
        return out;
    }
    std::iter::once(PLAIN)
        .chain(block.as_flattened().iter().flat_map(|v| v.to_le_bytes()))
        .collect()
}

pub fn unpack(data: &[u8], block: &mut Block) {
    match data.split_first() {
        None => block.fill([0; 2]),
        Some((&PLAIN, data)) => {
            for (to, b) in block.iter_mut().zip(data.as_chunks::<4>().0) {
                *to = [i16::from_le_bytes([b[0], b[1]]), i16::from_le_bytes([b[2], b[3]])];
            }
        }
        Some((kind, data)) => {
            let mut r = Reader { data, held: 0, count: 0 };
            let (mut a, mut b) = ([0; BLOCK], [0; BLOCK]);
            read(&mut r, &mut a);
            read(&mut r, &mut b);
            for (i, to) in block.iter_mut().enumerate() {
                *to = match kind {
                    0 => [a[i], b[i]],
                    1 => [a[i], a[i] - b[i]],
                    _ => [a[i] + b[i], a[i]],
                }
                .map(|v| v as i16);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(block: &Block) -> usize {
        let small = pack(block);
        let mut back = [[7; 2]; BLOCK];
        unpack(&small, &mut back);
        assert!(back == *block);
        small.len()
    }

    #[test]
    fn every_sample_comes_back() {
        assert_eq!(there_and_back(&[[0; 2]; BLOCK]), 0);
        let mut seed = 1u32;
        let mut noise = |loud: i32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 16) as i32 % (2 * loud + 1) - loud) as i16
        };
        let tone = |i: usize, hertz: f32| ((i as f32 * hertz * std::f32::consts::TAU / 48_000.0).sin() * 9_000.0) as i16;
        // A tone in the middle, two different ones, each side alone, and quiet noise
        assert!(there_and_back(&std::array::from_fn(|i| [tone(i, 300.0); 2])) < 900);
        assert!(there_and_back(&std::array::from_fn(|i| [tone(i, 300.0), tone(i, 500.0)])) < 1700);
        assert!(there_and_back(&std::array::from_fn(|i| [tone(i, 700.0), 0])) < 1200);
        assert!(there_and_back(&std::array::from_fn(|i| [0, tone(i, 700.0)])) < 1200);
        assert!(there_and_back(&std::array::from_fn(|_| [noise(20), noise(20)])) < 1700);
        // Nothing can be guessed here, so it is kept as it is.
        assert_eq!(there_and_back(&std::array::from_fn(|_| [noise(32_000), noise(32_000)])), 1 + 4 * BLOCK);
        // The largest steps there are, single loud samples, and an end that differs
        assert!(
            there_and_back(&std::array::from_fn(|i| if i % 2 == 0 {
                [i16::MIN, i16::MAX]
            } else {
                [i16::MAX, i16::MIN]
            })) <= 1 + 4 * BLOCK
        );
        for at in [0, 1, 2, 3, 127, 128, 1023] {
            for v in [i16::MIN, i16::MAX, 1, -1] {
                let mut b = [[0; 2]; BLOCK];
                b[at] = [v, 0];
                there_and_back(&b);
                b[at] = [v, v.wrapping_neg()];
                there_and_back(&b);
            }
        }
        for loud in [1, 3, 100, 3_000, 20_000] {
            for _ in 0..50 {
                there_and_back(&std::array::from_fn(|_| [noise(loud), noise(loud / 3 + 1)]));
            }
        }
    }

    /// Sound of a real clip: `RUSTYSTEEL_SOUND` is a file of 16 bit samples, two channels.
    #[test]
    #[ignore]
    fn real_sound_gets_smaller() {
        let data = std::fs::read(std::env::var("RUSTYSTEEL_SOUND").unwrap()).unwrap();
        let blocks: Vec<Block> = data
            .as_chunks::<{ 4 * BLOCK }>()
            .0
            .iter()
            .map(|b| std::array::from_fn(|i| std::array::from_fn(|c| i16::from_le_bytes([b[4 * i + 2 * c], b[4 * i + 2 * c + 1]]))))
            .collect();
        let began = std::time::Instant::now();
        let small: usize = blocks.iter().map(|b| pack(b).len()).sum();
        let took = began.elapsed();
        for b in &blocks {
            there_and_back(b);
        }
        let (all, long) = (blocks.len() * 4 * BLOCK, (blocks.len() * BLOCK) as f64 / 48_000.0);
        println!(
            "{:.1} % of the size, {:.3} % of a core",
            100.0 * small as f64 / all as f64,
            100.0 * took.as_secs_f64() / long
        );
    }
}
