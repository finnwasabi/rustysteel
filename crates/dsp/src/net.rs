//! The neural network of DeepFilterNet 3 in its low latency version (Schröter et al., MIT or Apache 2.0), one frame of
//! 10 ms at a time.
//!
//! Chosen by measuring on 69 files of VoiceBank-DEMAND (PESQ wide band, delay): the noisy sound 1.93, RNNoise 2.19 with
//! 20 ms, DeepFilterNet 2 low latency 2.81 with 20 ms, this one 2.96 with 20 ms, and the normal DeepFilterNet 3 3.05 but with
//! 40 ms. It is written out by hand because the network is fixed: this never allocates while sound runs, and it saves the
//! hundred crates of an ONNX runtime. The sound around it is in `clean.rs`.
use std::arch::x86_64::*;

/// Loudness bands, the lowest frequency bins that get their own filters, and frames that such a filter spans
pub const ERB: usize = 32;
pub const BINS: usize = 96;
pub const ORDER: usize = 5;
/// A real and an imaginary part for each frame
const COEFS: usize = ORDER * 2;
/// Channels inside the network
const C: usize = 64;
/// Size of a recurrent layer, and of the summary that the encoder makes of a frame
const H: usize = 512;
const LAYERS: usize = 6;

static PACKED: &[u8] = include_bytes!("../../../assets/voice/dfn3-ll.bin");
const MATRICES: usize = LAYERS * 2 * 3 * H * H;

/// Weights. The large ones stay in the program file, so they cost memory only once and only when used.
pub struct Net {
    w: Vec<f32>,
    /// The CPU has AVX2 and FMA
    fast: bool,
}

/// Half floats, without the special values that no weight has.
fn half(b: u16) -> f32 {
    let size = (b & 0x7fff) as u32;
    // Numbers below the normal range count in steps of 2^-24.
    let x = if size < 0x400 {
        size as f32 * 2f32.powi(-24)
    } else {
        f32::from_bits((size << 13) + (112 << 23))
    };
    if b >> 15 == 1 {
        -x
    } else {
        x
    }
}

impl Default for Net {
    fn default() -> Self {
        Self {
            w: PACKED[MATRICES..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| half(u16::from_le_bytes(*b)))
                .collect(),
            fast: is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"),
        }
    }
}

/// Hands out the weights one array after the other, in the order in which `tools/dfn-pack.py` wrote them.
struct Reader<'a> {
    large: &'a [u8],
    small: &'a [f32],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> &'a [f32] {
        let (a, b) = self.small.split_at(n);
        self.small = b;
        a
    }

    fn row(&mut self) -> &'a [f32; C] {
        self.take(C).try_into().expect("as long as asked")
    }

    fn matrix(&mut self) -> &'a [u8] {
        let (a, b) = self.large.split_at(3 * H * H);
        self.large = b;
        a
    }
}

type Rows<const N: usize> = [[f32; C]; N];

/// What the network remembers of the frames before. Where there are two of something, the second is the newest.
struct Past {
    erb: [[f32; ERB]; 3],
    /// Real and imaginary part
    spec: [[[f32; BINS]; 2]; 3],
    e0: [Rows<ERB>; 2],
    e1: [Rows<16>; 2],
    e2: [Rows<8>; 2],
    c0: [Rows<BINS>; ORDER],
    up8: [Rows<8>; 2],
    up32: [Rows<ERB>; 2],
    gru: [[f32; H]; LAYERS],
}

/// For one frame only
struct Work {
    e3: Rows<8>,
    c1: Rows<48>,
    wide: Rows<BINS>,
    up: Rows<16>,
    a: [f32; 3 * H],
    b: [f32; 3 * H],
}

pub struct State {
    past: Box<Past>,
    work: Box<Work>,
}

pub struct Output {
    /// Gain for each loudness band
    pub gains: [f32; ERB],
    /// Real and imaginary part for each frame, oldest first
    pub filters: [[f32; COEFS]; BINS],
}

impl Default for State {
    fn default() -> Self {
        // SAFETY: both hold nothing but floats, and zero bytes are the float zero. This way nothing goes over the stack.
        unsafe {
            Self {
                past: Box::<Past>::new_zeroed().assume_init(),
                work: Box::<Work>::new_zeroed().assume_init(),
            }
        }
    }
}

impl State {
    pub fn reset(&mut self) {
        // SAFETY: as in `default`.
        unsafe { std::ptr::write_bytes(&mut *self.past as *mut Past, 0, 1) };
    }

    pub fn step(&mut self, net: &Net, erb: &[f32; ERB], spec: &[[f32; BINS]; 2]) -> Output {
        let p = &mut *self.past;
        p.erb.rotate_left(1);
        p.erb[2] = *erb;
        p.spec.rotate_left(1);
        p.spec[2] = *spec;
        p.e0.swap(0, 1);
        p.e1.swap(0, 1);
        p.e2.swap(0, 1);
        p.c0.rotate_left(1);
        p.up8.swap(0, 1);
        p.up32.swap(0, 1);
        let r = Reader {
            large: PACKED,
            small: &net.w,
        };
        if net.fast {
            // SAFETY: the CPU has both, that was checked when the weights were loaded.
            unsafe { fast(p, &mut self.work, r) }
        } else {
            run::<false>(p, &mut self.work, r)
        }
    }
}

#[target_feature(enable = "avx2,fma")]
fn fast(p: &mut Past, k: &mut Work, r: Reader) -> Output {
    run::<true>(p, k, r)
}

/// `F`: with AVX2 and FMA
#[inline(always)]
fn run<const F: bool>(p: &mut Past, k: &mut Work, mut r: Reader) -> Output {
    let r = &mut r;
    let [g0, g1, g2, g3, g4, g5] = &mut p.gru;

    // Encoder, loudness side
    p.e0[1] = [[0.0; C]; ERB];
    for past in &p.erb {
        for shift in 0..3 {
            let w = r.row();
            for (f, y) in p.e0[1].iter_mut().enumerate() {
                if let Some(x) = (f + shift).checked_sub(1).and_then(|i| past.get(i)) {
                    for c in 0..C {
                        y[c] = fma::<F>(*x, w[c], y[c]);
                    }
                }
            }
        }
    }
    finish(&mut p.e0[1], r.row());
    across::<F, _, 16>(p.e0.each_ref(), &mut k.wide, 2, r);
    mix::<F>(&k.wide, &mut p.e1[1], r);
    across::<F, _, 8>(p.e1.each_ref(), &mut k.wide, 2, r);
    mix::<F>(&k.wide, &mut p.e2[1], r);
    across::<F, _, 8>(p.e2.each_ref(), &mut k.wide, 1, r);
    mix::<F>(&k.wide, &mut k.e3, r);

    // Encoder, spectrum side. One half of the channels sees the real part, the other half the imaginary part.
    k.wide = [[0.0; C]; BINS];
    for [re, im] in &p.spec {
        for shift in 0..3 {
            let w = r.row();
            for (f, y) in k.wide.iter_mut().enumerate() {
                if let Some(i) = (f + shift).checked_sub(1).filter(|i| *i < BINS) {
                    for c in 0..C {
                        y[c] = fma::<F>(if c < C / 2 { re[i] } else { im[i] }, w[c], y[c]);
                    }
                }
            }
        }
    }
    let [.., before, now] = &mut p.c0;
    mix::<F>(&k.wide, now, r);
    across::<F, _, 48>([before, now], &mut k.wide, 2, r);
    mix::<F>(&k.wide, &mut k.c1, r);
    let mut emb = [0.0; H];
    grouped::<F, 32>(k.c1.as_flattened(), &mut emb, r.take(48 * C * 32));
    for (y, x) in emb.iter_mut().zip(k.e3.as_flattened()) {
        *y = y.max(0.0) + x;
    }
    let mut x = [0.0; H];
    dense::<F, 32>(&emb, &mut x, r);
    gru::<F>(&x, g0, &mut k.a, &mut k.b, r);
    dense::<F, 32>(g0, &mut emb, r);

    // Gains for the loudness bands
    dense::<F, 32>(&emb, &mut x, r);
    gru::<F>(&x, g1, &mut k.a, &mut k.b, r);
    gru::<F>(g1, g2, &mut k.a, &mut k.b, r);
    dense::<F, 32>(g2, &mut x, r);
    p.up8[1].as_flattened_mut().copy_from_slice(&x);
    join::<F>(&k.e3, &mut p.up8[1], r);
    across::<F, _, 8>(p.up8.each_ref(), &mut k.wide, 1, r);
    mix::<F>(&k.wide, &mut k.up[..8], r);
    join::<F>(&p.e2[1], &mut k.up[..8], r);
    spread::<F>(&k.up[..8], &mut k.wide[..16], r);
    mix::<F>(&k.wide, &mut k.up, r);
    join::<F>(&p.e1[1], &mut k.up, r);
    spread::<F>(&k.up, &mut k.wide[..ERB], r);
    mix::<F>(&k.wide, &mut p.up32[1], r);
    join::<F>(&p.e0[1], &mut p.up32[1], r);
    let mut gains = [0.0; ERB];
    for x in &p.up32 {
        for shift in 0..3 {
            let w = r.row();
            for (f, y) in gains.iter_mut().enumerate() {
                if let Some(x) = (f + shift).checked_sub(1).and_then(|i| x.get(i)) {
                    *y += dot::<F>(x, w);
                }
            }
        }
    }
    let bias = r.take(1)[0];
    for g in &mut gains {
        *g = sigmoid(*g + bias);
    }

    // Filters for the lowest bins
    dense::<F, 64>(&emb, &mut x, r);
    gru::<F>(&x, g3, &mut k.a, &mut k.b, r);
    gru::<F>(g3, g4, &mut k.a, &mut k.b, r);
    gru::<F>(g4, g5, &mut k.a, &mut k.b, r);
    grouped::<F, 32>(&emb, &mut x, r.take(H * 32));
    for (x, g) in x.iter_mut().zip(&*g5) {
        *x += g;
    }
    let time = r.take(ORDER * COEFS * C / 2);
    let (point, bias) = (r.take(COEFS * COEFS), r.take(COEFS));
    let mut filters = [[0.0; COEFS]; BINS];
    grouped::<F, 60>(&x, filters.as_flattened_mut(), r.take(H * 60));
    for (f, y) in filters.iter_mut().enumerate() {
        let a: [f32; COEFS] = std::array::from_fn(|o| {
            let mut sum = [0f32; C / 4];
            for (x, w) in p.c0.iter().zip(time.as_chunks::<{ COEFS * C / 2 }>().0) {
                let x = &x[f].as_chunks::<{ C / 4 }>().0[o / ORDER * 2..][..2];
                let w = &w.as_chunks::<{ C / 4 }>().0[o * 2..][..2];
                for i in 0..C / 4 {
                    sum[i] = fma::<F>(x[0][i], w[0][i], fma::<F>(x[1][i], w[1][i], sum[i]));
                }
            }
            sum.iter().sum()
        });
        for (o, y) in y.iter_mut().enumerate() {
            let sum = a.iter().enumerate().fold(bias[o], |s, (i, a)| s + a * point[i * COEFS + o]);
            *y = tanh(*y) + sum.max(0.0);
        }
    }
    Output { gains, filters }
}

/// Without FMA in the CPU, `mul_add` would be a slow library call.
#[inline(always)]
fn fma<const F: bool>(a: f32, b: f32, c: f32) -> f32 {
    if F {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

#[inline(always)]
fn dot<const F: bool>(a: &[f32], b: &[f32]) -> f32 {
    let mut s = [0f32; 16];
    for (a, b) in a.as_chunks::<16>().0.iter().zip(b.as_chunks::<16>().0) {
        for i in 0..16 {
            s[i] = fma::<F>(a[i], b[i], s[i]);
        }
    }
    s.iter().sum()
}

/// Bias, then everything below zero is cut off.
#[inline(always)]
fn finish(y: &mut [[f32; C]], bias: &[f32; C]) {
    for y in y {
        for (y, b) in y.iter_mut().zip(bias) {
            *y = (*y + b).max(0.0);
        }
    }
}

/// Every channel looks at its neighbours in frequency, in the frame before and in this one. Fills the first `M` rows.
#[inline(always)]
fn across<const F: bool, const N: usize, const M: usize>(x: [&Rows<N>; 2], y: &mut [[f32; C]], stride: usize, r: &mut Reader) {
    let y = &mut y[..M];
    y.fill([0.0; C]);
    for x in x {
        for shift in 0..3 {
            let w = r.row();
            for (f, y) in y.iter_mut().enumerate() {
                if let Some(x) = (f * stride + shift).checked_sub(1).and_then(|i| x.get(i)) {
                    for c in 0..C {
                        y[c] = fma::<F>(x[c], w[c], y[c]);
                    }
                }
            }
        }
    }
}

/// The reverse with a stride of two: twice as many frequencies.
#[inline(always)]
fn spread<const F: bool>(x: &[[f32; C]], y: &mut [[f32; C]], r: &mut Reader) {
    y.fill([0.0; C]);
    for shift in 0..3 {
        let w = r.row();
        for (f, x) in x.iter().enumerate() {
            if let Some(y) = (f * 2 + shift).checked_sub(1).and_then(|i| y.get_mut(i)) {
                for c in 0..C {
                    y[c] = fma::<F>(x[c], w[c], y[c]);
                }
            }
        }
    }
}

/// Every frequency mixes its channels.
#[inline(always)]
fn mix<const F: bool>(x: &[[f32; C]], y: &mut [[f32; C]], r: &mut Reader) {
    let w = r.take(C * C);
    for (x, y) in x.iter().zip(y.iter_mut()) {
        *y = [0.0; C];
        columns::<F, _>(x, w, y);
    }
    finish(y, r.row());
}

/// Adds what the encoder saw at the same resolution.
#[inline(always)]
fn join<const F: bool>(x: &[[f32; C]], y: &mut [[f32; C]], r: &mut Reader) {
    let (w, b) = (r.row(), r.row());
    for (x, y) in x.iter().zip(y) {
        for c in 0..C {
            y[c] += fma::<F>(x[c], w[c], b[c]).max(0.0);
        }
    }
}

/// `y += w x`, with the weights of one input next to each other. Four inputs at a time save most of the traffic of `y`.
#[inline(always)]
fn columns<const F: bool, const N: usize>(x: &[f32], w: &[f32], y: &mut [f32; N]) {
    let mut sum = *y;
    for (x, w) in x.as_chunks::<4>().0.iter().zip(w.as_chunks::<N>().0.as_chunks::<4>().0) {
        for i in 0..N {
            let far = fma::<F>(x[2], w[2][i], fma::<F>(x[3], w[3][i], sum[i]));
            sum[i] = fma::<F>(x[0], w[0][i], fma::<F>(x[1], w[1][i], far));
        }
    }
    *y = sum;
}

/// A dense layer cut into independent groups of `O` outputs each.
#[inline(always)]
fn grouped<const F: bool, const O: usize>(x: &[f32], y: &mut [f32], w: &[f32]) {
    let n = x.len() * O / y.len();
    y.fill(0.0);
    for ((x, y), w) in x.chunks_exact(n).zip(y.as_chunks_mut::<O>().0).zip(w.chunks_exact(n * O)) {
        columns::<F, _>(x, w, y);
    }
}

#[inline(always)]
fn dense<const F: bool, const O: usize>(x: &[f32; H], y: &mut [f32; H], r: &mut Reader) {
    grouped::<F, O>(x, y, r.take(H * O));
    for y in y {
        *y = y.max(0.0);
    }
}

#[inline(always)]
fn gru<const F: bool>(x: &[f32; H], h: &mut [f32; H], a: &mut [f32; 3 * H], b: &mut [f32; 3 * H], r: &mut Reader) {
    rows::<F>(x, r.matrix(), r.take(3 * H), a);
    rows::<F>(h, r.matrix(), r.take(3 * H), b);
    let bias = r.take(6 * H);
    for (y, b) in a.iter_mut().chain(b.iter_mut()).zip(bias) {
        *y += b;
    }
    for i in 0..H {
        let keep = sigmoid(a[i] + b[i]);
        let reset = sigmoid(a[H + i] + b[H + i]);
        let new = tanh(fma::<F>(reset, b[2 * H + i], a[2 * H + i]));
        h[i] = fma::<F>(keep, h[i] - new, new);
    }
}

/// `y = w x` in whole numbers: 14 bits for `x`, 8 for the weights. Nearly all the work of the network is here.
#[inline(always)]
fn rows<const F: bool>(x: &[f32; H], w: &[u8], scale: &[f32], y: &mut [f32; 3 * H]) {
    let top = x.iter().fold(1e-9f32, |m, x| m.max(x.abs()));
    let mut whole = [0i16; H];
    for (o, x) in whole.iter_mut().zip(x) {
        *o = (x * (8191.0 / top)) as i16;
    }
    for ((w, scale), y) in w.as_chunks::<H>().0.iter().zip(scale).zip(y) {
        let sum = if F {
            // SAFETY: `F` is set only where the CPU has AVX2.
            unsafe { whole_dot(&whole, w) }
        } else {
            whole.iter().zip(w).map(|(x, w)| *x as i32 * *w as i8 as i32).sum()
        };
        *y = sum as f32 * scale * (top / 8191.0);
    }
}

#[inline]
#[target_feature(enable = "avx2")]
fn whole_dot(x: &[i16; H], w: &[u8]) -> i32 {
    let w: &[u8; H] = w.try_into().expect("one row");
    let mut s = [_mm256_setzero_si256(); 4];
    for i in (0..H).step_by(64) {
        for (j, s) in s.iter_mut().enumerate() {
            // SAFETY: `i + j * 16 + 16` is never past `H`, the length of both.
            let (x, w) = unsafe {
                (
                    _mm256_loadu_si256(x.as_ptr().add(i + j * 16).cast()),
                    _mm_loadu_si128(w.as_ptr().add(i + j * 16).cast()),
                )
            };
            *s = _mm256_add_epi32(*s, _mm256_madd_epi16(x, _mm256_cvtepi8_epi16(w)));
        }
    }
    let s = _mm256_add_epi32(_mm256_add_epi32(s[0], s[1]), _mm256_add_epi32(s[2], s[3]));
    let s = _mm_add_epi32(_mm256_castsi256_si128(s), _mm256_extracti128_si256::<1>(s));
    let s = _mm_add_epi32(s, _mm_shuffle_epi32::<0b01_00_11_10>(s));
    _mm_cvtsi128_si32(_mm_add_epi32(s, _mm_shuffle_epi32::<0b10_11_00_01>(s)))
}

/// Close to `f32::exp`, and in a form that the compiler can do for eight numbers at once.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.clamp(-87.0, 87.0) * std::f32::consts::LOG2_E;
    // Adding this number rounds to a whole one, and leaves it in the lowest bits.
    const ROUND: f32 = 12_582_912.0;
    let n = x + ROUND;
    let f = (x - (n - ROUND)) * std::f32::consts::LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (1.0 / 6.0 + f * (1.0 / 24.0 + f * (1.0 / 120.0 + f / 720.0)))));
    f32::from_bits((p.to_bits() as i32).wrapping_add((n.to_bits() as i32) << 23) as u32)
}

#[inline(always)]
fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + exp(-x))
}

#[inline(always)]
fn tanh(x: f32) -> f32 {
    1.0 - 2.0 / (1.0 + exp(2.0 * x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_functions_are_close() {
        for i in -8000..8000 {
            let x = i as f32 * 0.01;
            assert!((exp(x) / x.exp() - 1.0).abs() < 2e-5, "exp({x})");
            assert!((tanh(x) - x.tanh()).abs() < 3e-7, "tanh({x})");
        }
        for (bits, x) in [(0x3c00, 1.0), (0xc000, -2.0), (0x0400, 6.103_515_6e-5), (1, 5.960_464_5e-8), (0, 0.0)] {
            assert_eq!(half(bits), x);
        }
    }

    #[test]
    fn both_versions_agree_and_use_every_weight() {
        let run = |fast: bool, drop: usize| {
            let mut net = Net::default();
            net.fast &= fast;
            net.w.truncate(net.w.len() - drop);
            let mut s = State::default();
            let mut all = vec![];
            for t in 0..30 {
                let erb = std::array::from_fn(|i| ((i * 7 + t * 3) as f32).sin() * 0.3);
                let spec = [0.0, 1.0].map(|p| std::array::from_fn(|i| ((i * 5 + t * 11) as f32 + p).cos()));
                let o = s.step(&net, &erb, &spec);
                all.extend(o.gains);
                all.extend(o.filters.as_flattened());
            }
            all
        };
        let (a, b) = (run(true, 0), run(false, 0));
        assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-3));
        assert!(std::panic::catch_unwind(|| run(true, 1)).is_err(), "there are weights that nothing reads");
    }
}
