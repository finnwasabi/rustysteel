//! Measured heads: for every direction around the listener, what reaches each ear and when. See `tools/hrtf-pack.py`.
use realfft::{num_complex::Complex, RealFftPlanner};

pub const TAPS: usize = 256;
pub const BINS: usize = TAPS / 2 + 1;
const STEP: usize = 5;
const RING: usize = 360 / STEP;
const RATE: f64 = 48_000.0;
static DATA: &[u8] = include_bytes!("../../../assets/hrtf/sadie2.bin");

const NAME: usize = 8;
const EAR: usize = 2 + BINS * 2;
const HEAD: usize = NAME + RING * 2 * EAR;

#[derive(Clone)]
struct Ear {
    /// Samples
    delay: f64,
    /// dB
    level: [f64; BINS],
}

/// One head. Directions are degrees, 0 in front, positive to the left.
pub struct Head {
    ring: Vec<[Ear; 2]>,
}

/// What a sound from one direction becomes at one ear: a delay in samples, then a minimum phase filter.
pub struct Path {
    pub delay: f64,
    pub filter: Vec<f64>,
}

pub fn names() -> Vec<String> {
    let count = u16::from_le_bytes([DATA[6], DATA[7]]) as usize;
    (0..count)
        .map(|i| String::from_utf8_lossy(&DATA[8 + i * HEAD..][..NAME]).trim_end_matches('\0').to_string())
        .collect()
}

impl Head {
    pub fn load(name: &str) -> Option<Self> {
        let i = names().iter().position(|n| n == name)?;
        let data = &DATA[8 + i * HEAD + NAME..][..HEAD - NAME];
        let ear = |d: &[u8]| {
            let v = |k: usize| i16::from_le_bytes([d[k * 2], d[k * 2 + 1]]) as f64;
            Ear {
                delay: v(0) / 256.0,
                level: std::array::from_fn(|b| v(b + 1) / 100.0),
            }
        };
        Some(Self {
            ring: data
                .as_chunks::<{ EAR * 2 }>()
                .0
                .iter()
                .map(|d| [ear(&d[..EAR]), ear(&d[EAR..])])
                .collect(),
        })
    }

    /// Makes front and back easier to tell apart. A direction and its mirror image behind the listener reach the ears
    /// at the same times and differ in colour only, so that difference, above 1 kHz, is scaled by `1 + amount`.
    /// What both have in common stays, and with it left and right.
    pub fn emphasise(&mut self, amount: f64) {
        for front in (0..RING).filter(|i| *i < RING / 4 || *i > RING * 3 / 4) {
            let back = (RING * 3 / 2 - front) % RING;
            for e in 0..2 {
                for b in 0..BINS {
                    let octaves = (b as f64 * RATE / TAPS as f64 / 1000.0).log2().clamp(0.0, 1.0);
                    let more = (self.ring[front][e].level[b] - self.ring[back][e].level[b]) / 2.0 * amount * octaves;
                    self.ring[front][e].level[b] += more;
                    self.ring[back][e].level[b] -= more;
                }
            }
        }
    }

    /// Takes out the colour that a stereo pair at `angle` would add, by one correction for all directions, so cues stay.
    pub fn neutralise(&mut self, angle: f64, amount: f64) {
        let pair = [self.at(angle), self.at(-angle)];
        // Power of both speakers, averaged over the ears, because music on the two sides is mostly unrelated above the bass
        let level: Vec<f64> = (0..BINS)
            .map(|b| pair.iter().flatten().map(|e| 10f64.powf(e.level[b] / 10.0)).sum::<f64>() / 2.0)
            .map(|p| 10.0 * p.log10())
            .collect();
        // Smoothed over a third of an octave: narrow notches differ between listeners and must not be filled in.
        let smooth: Vec<f64> = (0..BINS)
            .map(|b| {
                let (lo, hi) = ((b as f64 * 0.89).floor() as usize, ((b as f64 * 1.12).ceil() as usize).min(BINS - 1));
                level[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
            })
            .collect();
        for r in &mut self.ring {
            for e in r {
                for (l, s) in e.level.iter_mut().zip(&smooth) {
                    *l -= s * amount;
                }
            }
        }
    }

    fn at(&self, angle: f64) -> [Ear; 2] {
        let x = angle.rem_euclid(360.0) / STEP as f64;
        let (i, k) = (x.floor() as usize % RING, x.fract());
        let (a, b) = (&self.ring[i], &self.ring[(i + 1) % RING]);
        let mix = |p: f64, q: f64| p + (q - p) * k;
        std::array::from_fn(|e| Ear {
            delay: mix(a[e].delay, b[e].delay),
            level: std::array::from_fn(|n| mix(a[e].level[n], b[e].level[n])),
        })
    }

    pub fn paths(&self, angle: f64) -> [Path; 2] {
        self.at(angle).map(|e| Path {
            delay: e.delay,
            filter: minimum_phase(&e.level),
        })
    }
}

/// Filter with these levels (dB) and the shortest possible delay, through the real cepstrum.
/// Worked out on a longer transform, so that deep notches do not wrap around in time.
fn minimum_phase(level: &[f64; BINS]) -> Vec<f64> {
    const LONG: usize = TAPS * 8;
    let mut plan = RealFftPlanner::<f64>::new();
    let (to, from) = (plan.plan_fft_forward(LONG), plan.plan_fft_inverse(LONG));
    let per_db = std::f64::consts::LN_10 / 20.0;
    let mut spectrum: Vec<Complex<f64>> = (0..=LONG / 2)
        .map(|i| {
            let (b, k) = (i / 8, (i % 8) as f64 / 8.0);
            let l = level[b] + (level[(b + 1).min(BINS - 1)] - level[b]) * k;
            Complex::new(l * per_db, 0.0)
        })
        .collect();
    let mut time = vec![0.0; LONG];
    from.process(&mut spectrum, &mut time).expect("sizes match");
    let scale = 1.0 / LONG as f64;
    for (i, t) in time.iter_mut().enumerate() {
        *t *= scale
            * match i {
                0 => 1.0,
                i if i < LONG / 2 => 2.0,
                i if i == LONG / 2 => 1.0,
                _ => 0.0,
            };
    }
    to.process(&mut time, &mut spectrum).expect("sizes match");
    for s in &mut spectrum {
        *s = s.exp();
    }
    // Real signals have no imaginary part at the ends, rounding may leave a trace.
    spectrum[0].im = 0.0;
    spectrum[LONG / 2].im = 0.0;
    from.process(&mut spectrum, &mut time).expect("sizes match");
    time.truncate(TAPS);
    for (i, t) in time.iter_mut().enumerate() {
        let left = (TAPS - i) as f64 / 32.0;
        *t *= scale
            * if left < 1.0 {
                0.5 - 0.5 * (std::f64::consts::PI * left).cos()
            } else {
                1.0
            };
    }
    time
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads_are_there_and_sensible() {
        let n = names();
        assert_eq!((n.len(), n[0].as_str(), n[19].as_str()), (20, "D1", "H20"));
        for name in n {
            let h = Head::load(&name).unwrap();
            let itd = |a: f64| {
                let p = h.paths(a);
                (p[1].delay - p[0].delay) / RATE * 1e6
            };
            assert!((150.0..400.0).contains(&itd(30.0)), "{name} {}", itd(30.0));
            assert!((500.0..900.0).contains(&itd(90.0)), "{name} {}", itd(90.0));
            assert!(itd(0.0).abs() < 60.0 && (itd(30.0) + itd(-30.0)).abs() < 120.0, "{name}");
            let e = |a: f64| h.paths(a).map(|p| p.filter.iter().map(|x| x * x).sum::<f64>());
            assert!(e(90.0)[0] > e(90.0)[1] * 10.0 && e(-90.0)[1] > e(-90.0)[0] * 10.0, "{name}");
        }
    }

    #[test]
    fn emphasis_moves_front_and_back_apart_and_keeps_their_middle() {
        let plain = Head::load("D1").unwrap();
        let mut more = Head::load("D1").unwrap();
        more.emphasise(0.5);
        let at = |h: &Head, a: f64, b: usize| h.at(a)[0].level[b];
        for b in [30, 60, 90] {
            let (f, k) = (at(&plain, 30.0, b), at(&plain, 150.0, b));
            let (f2, k2) = (at(&more, 30.0, b), at(&more, 150.0, b));
            assert!((f + k - f2 - k2).abs() < 1e-9 && ((f - k) * 1.5 - (f2 - k2)).abs() < 1e-9);
            assert_eq!(at(&plain, 90.0, b), at(&more, 90.0, b));
        }
    }

    #[test]
    fn filters_have_the_measured_levels() {
        let h = Head::load("D1").unwrap();
        let (e, p) = (h.at(30.0), h.paths(30.0));
        for ear in 0..2 {
            for b in [2, 5, 11, 21, 43, 64] {
                let w = std::f64::consts::TAU * b as f64 / TAPS as f64;
                let (re, im) = p[ear]
                    .filter
                    .iter()
                    .enumerate()
                    .fold((0.0, 0.0), |(r, i), (n, x)| (r + x * (w * n as f64).cos(), i - x * (w * n as f64).sin()));
                let got = 20.0 * f64::hypot(re, im).log10();
                assert!(
                    (got - e[ear].level[b]).abs() < 0.5,
                    "ear {ear} bin {b}: {got} dB, wanted {}",
                    e[ear].level[b]
                );
            }
        }
    }
}
