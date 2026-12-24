//! Measured heads: for every direction around the listener, what reaches each ear and when. See `tools/hrtf-pack.py`.
use realfft::{num_complex::Complex, RealFftPlanner};

pub const TAPS: usize = 256;
pub const BINS: usize = TAPS / 2 + 1;
const STEP: usize = 5;
const RING: usize = 360 / STEP;
const RATE: f64 = 48_000.0;
const LONG: usize = TAPS * 8;
/// Hz between which an aligned head loses the delay between the ears
const TIMED: (f64, f64) = (1050.0, 3000.0);
/// Samples by which the treble of an aligned head comes later than on average at the near ear. What the far ear gets
/// ahead of time needs that room.
const LATER: f64 = 5.0;
const REPAIRS: usize = 2;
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
#[derive(Clone)]
pub struct Head {
    ring: Vec<[Ear; 2]>,
    /// The delay in the treble for both ears and all directions, and how far ahead of time a filter may begin
    common: Option<(f64, f64)>,
}

/// What a sound from one direction becomes at one ear: a delay in samples, then a minimum phase filter.
pub struct Path {
    pub delay: f64,
    pub filter: Vec<f64>,
}

impl Path {
    /// Level and phase at a frequency in bins of 187.5 Hz, any fraction of them
    fn at(&self, bin: f64) -> Complex<f64> {
        let turn = -std::f64::consts::TAU * bin / TAPS as f64;
        let z = Complex::from_polar(1.0, turn);
        let sum = self.filter.iter().rev().fold(Complex::<f64>::ZERO, |s, x| s * z + x);
        sum * Complex::from_polar(1.0, turn * self.delay)
    }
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
            common: None,
        })
    }

    /// Moves the ears apart, or together below 1: the time between them grows as with a larger head, levels stay.
    pub fn resize(&mut self, scale: f64) {
        // Exactly as measured at 1, without rounding.
        for ears in self.ring.iter_mut().filter(|_| scale != 1.0) {
            let middle = (ears[0].delay + ears[1].delay) / 2.0;
            ears.iter_mut().for_each(|e| e.delay = middle + (e.delay - middle) * scale);
        }
    }

    /// From now on `paths` has the measured delays up to `TIMED.0` only. Above, they turn into one that is common to both
    /// ears and all directions, see `aligned`. `ahead`: whole samples that are free before the sound.
    pub fn align(&mut self, ahead: f64) {
        let near = self.ring.iter().map(|e| e[0].delay.min(e[1].delay)).sum::<f64>() / RING as f64;
        // A whole number, so that nothing rings in the highest treble.
        self.common = Some((near.round() + LATER, ahead));
    }

    /// Makes both sides the mean of what was measured. No head is the same on both sides, and what is in the middle of the
    /// music would lean to one side and sound different in each ear.
    pub fn mirror(&mut self) {
        let old = self.ring.clone();
        for (i, ears) in self.ring.iter_mut().enumerate() {
            for (e, ear) in ears.iter_mut().enumerate() {
                let (a, b) = (&old[i][e], &old[(RING - i) % RING][1 - e]);
                ear.delay = (a.delay + b.delay) / 2.0;
                ear.level = std::array::from_fn(|n| (a.level[n] + b.level[n]) / 2.0);
            }
        }
        // Heads change nothing in the deep bass, and nobody could measure it there.
        for ears in &mut self.ring {
            let deep = power(ears, 1);
            ears.iter_mut().for_each(|e| e.level[0] = deep);
        }
    }

    /// Takes the colour out of the sound and leaves the sides alone: whatever is done to one ear is done to the other.
    ///
    /// Directions in front and beside the listener come out flat, for both ears together, because time and level between
    /// the ears are enough to tell them apart. A sound behind has the same times as its mirror image in front, so there
    /// only colour is left: the difference between the two stays, larger by `emphasis` above 1 kHz, and within `MOST`.
    pub fn neutralise(&mut self, emphasis: f64, amount: f64) {
        const MOST: f64 = 8.0;
        let level: Vec<[f64; BINS]> = self.ring.iter().map(|r| std::array::from_fn(|b| power(r, b))).collect();
        for (i, ears) in self.ring.iter_mut().enumerate() {
            let angle = (i * STEP).min(360 - i * STEP);
            let behind = ((angle as f64 - 100.0) / 30.0).clamp(0.0, 1.0);
            let across = &level[(180 - angle) / STEP];
            let difference = smooth(&std::array::from_fn(|b| level[i][b] - across[b]));
            for b in 0..BINS {
                let octaves = (b as f64 * RATE / TAPS as f64 / 1000.0).log2().clamp(0.0, 1.0);
                let cue = MOST * (difference[b] * (1.0 + emphasis * octaves) / MOST).tanh() * behind;
                let change = (cue - level[i][b]) * amount;
                ears.iter_mut().for_each(|e| e.level[b] += change);
            }
        }
    }

    /// Turns the far ear down where the same sound on two speakers at `angle` would lose more than `most` dB against
    /// unrelated sound, see `agreement`. For a few heads that takes nothing away, for others some dB around 1.8 kHz.
    pub fn part(&mut self, angle: f64, most: f64) {
        let late = self.late(angle);
        for _ in 0..12 {
            let lost = self.agreement(angle).map(|a| (-most - a).max(0.0));
            if lost.iter().all(|l| *l < 0.05) {
                break;
            }
            for (i, ears) in self.ring.iter_mut().enumerate().filter(|(i, _)| *i != 0 && *i != RING / 2) {
                let far = if i < RING / 2 { 1 } else { 0 };
                for (b, lost) in lost.iter().enumerate() {
                    let before = power(ears, b);
                    ears[far].level[b] -= lost;
                    let change = before - power(ears, b);
                    ears.iter_mut().for_each(|e| e.level[b] += change);
                }
            }
            // The filters of the two ears are less alike now, which also moves them in time.
            let moved = self.late(angle) - late;
            for (i, ears) in self.ring.iter_mut().enumerate() {
                ears[if i < RING / 2 { 1 } else { 0 }].delay -= moved;
            }
        }
    }

    /// How much later the right ear hears a sound from `angle`, in samples, where the ear judges by time: 300 to 1500 Hz
    fn late(&self, angle: f64) -> f64 {
        let paths = self.paths(angle);
        // Eight steps in each bin, because there are only seven bins in this range.
        let cross: Vec<(f64, Complex<f64>)> = (13..=64)
            .map(|k| {
                let bin = k as f64 / 8.0;
                let [l, r] = paths.each_ref().map(|p| p.at(bin));
                (-std::f64::consts::TAU * bin / TAPS as f64, l * r.conj())
            })
            .collect();
        let at = |t: f64| cross.iter().map(|(w, c)| (c * Complex::from_polar(1.0, w * t)).re).sum::<f64>();
        let best = |around: f64, step: f64, steps: i32| {
            let all = (-steps..=steps).map(|i| around + i as f64 * step);
            all.max_by(|a, b| at(*a).total_cmp(&at(*b))).unwrap_or(around)
        };
        best(best(best(0.0, 2.0, 25), 0.2, 10), 0.02, 10)
    }

    /// How much louder in dB the same sound on two speakers at `angle` on both sides gets than unrelated sound on them.
    /// Where one ear hears both speakers at different times they cancel each other out, most of all around 1.5 kHz.
    pub fn agreement(&self, angle: f64) -> [f64; BINS] {
        let paths = self.paths(angle);
        let both: [_; BINS] = std::array::from_fn(|b| paths.each_ref().map(|p| p.at(b as f64)));
        // Power is smoothed here, and not dB, or narrow dips would count too much.
        let mean = |f: &dyn Fn(&[Complex<f64>; 2]) -> f64, b: usize| {
            let (lo, hi) = third(b);
            both[lo..=hi].iter().map(f).sum::<f64>()
        };
        std::array::from_fn(|b| 10.0 * (mean(&|e| (e[0] + e[1]).norm_sqr(), b) / mean(&|e| e[0].norm_sqr() + e[1].norm_sqr(), b)).log10())
    }

    /// Adds levels in dB to every direction.
    pub fn colour(&mut self, level: &[f64; BINS], amount: f64) {
        for l in self.ring.iter_mut().flatten() {
            l.level.iter_mut().zip(level).for_each(|(l, c)| *l += c * amount);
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
        self.at(angle).map(|e| match self.common {
            Some((common, ahead)) => Path {
                delay: -ahead,
                filter: aligned(&e, common, ahead),
            },
            None => Path {
                delay: e.delay,
                filter: minimum_phase(&e.level),
            },
        })
    }
}

/// Both ears together in dB
fn power(ears: &[Ear; 2], bin: usize) -> f64 {
    10.0 * ears.iter().map(|e| 10f64.powf(e.level[bin] / 10.0)).sum::<f64>().log10()
}

/// First and last bin of a third of an octave
fn third(b: usize) -> (usize, usize) {
    ((b as f64 * 0.89).floor() as usize, ((b as f64 * 1.12).ceil() as usize).min(BINS - 1))
}

/// Narrow peaks and notches differ from listener to listener, so a correction must not follow them.
fn smooth(level: &[f64; BINS]) -> [f64; BINS] {
    std::array::from_fn(|b| {
        let (lo, hi) = third(b);
        level[lo..=hi].iter().sum::<f64>() / (hi - lo + 1) as f64
    })
}

/// Filter with these levels (dB) and the shortest possible delay
fn minimum_phase(level: &[f64; BINS]) -> Vec<f64> {
    shorten(shortest(level), TAPS)
}

/// Filter for one ear with its measured delay in the bass and the middle, and `common` in the treble. The first sample is
/// `ahead` before the start of time.
///
/// A sound between two virtual speakers reaches each ear twice, and where it comes at different times the two cancel each
/// other out. In the treble the ear does not follow the wave and judges sides by level, so there the delays can go (as in
/// Zaunschirm, Schörkhuber and Höldrich, Binaural rendering of Ambisonic signals by HRIR time alignment, 2018). They
/// leave the delay after that frozen as an angle, which is about half a turn between front left and right and would keep
/// them apart in all of the treble. Here it goes to the nearest whole turn, so everything adds up again.
fn aligned(ear: &Ear, common: f64, ahead: f64) -> Vec<f64> {
    let turn = |bin: usize, delay: f64| std::f64::consts::TAU * bin as f64 / LONG as f64 * delay;
    let mut more = ear.delay - common;
    // Counted from an ear that has no delay, or the far one would change its mind too late.
    let turns = ((more + LATER) * TIMED.0 / RATE + 0.6).floor() * std::f64::consts::TAU;
    let make = |level: &[f64; BINS], more: f64| {
        let mut spectrum = shortest(level);
        for (i, s) in spectrum.iter_mut().enumerate() {
            let hertz = i as f64 * RATE / LONG as f64;
            let along = ((hertz / TIMED.0).ln() / (TIMED.1 / TIMED.0).ln()).clamp(0.0, 1.0);
            let keep = 0.5 + 0.5 * (std::f64::consts::PI * along).cos();
            *s *= Complex::from_polar(1.0, -turn(i, more * keep + common + ahead) - turns * (1.0 - keep));
        }
        let mut h = shorten(spectrum, TAPS * 2);
        // What would come even earlier is cut off, softly.
        for (i, h) in h.iter_mut().take(8).enumerate() {
            *h *= 0.5 - 0.5 * (std::f64::consts::PI * (i as f64 + 0.5) / 8.0).cos();
        }
        h
    };
    // That costs the far ear some level and moves its bass, so both are put right again.
    let wanted = shortest(&ear.level);
    let mut level = ear.level;
    for _ in 0..REPAIRS {
        let got = transform(&make(&level, more));
        let lost = smooth(&std::array::from_fn(|b| ear.level[b] - 20.0 * got[b * 8].norm().max(1e-9).log10()));
        level.iter_mut().zip(lost).for_each(|(l, x)| *l += x);
        let (mut early, mut all) = (0.0, 0.0);
        for i in 13..43 {
            // 300 to 1000 Hz
            let c = got[i] * wanted[i].conj() * Complex::from_polar(1.0, turn(i, ear.delay + ahead));
            early += c.im * turn(i, 1.0);
            all += c.norm() * turn(i, 1.0).powi(2);
        }
        more += early / all;
    }
    make(&level, more)
}

fn transform(h: &[f64]) -> Vec<Complex<f64>> {
    let to = RealFftPlanner::<f64>::new().plan_fft_forward(LONG);
    let mut time = vec![0.0; LONG];
    time[..h.len()].copy_from_slice(h);
    let mut spectrum = to.make_output_vec();
    to.process(&mut time, &mut spectrum).expect("sizes match");
    spectrum
}

/// Spectrum with these levels and the shortest possible delay, through the real cepstrum.
/// Worked out on a longer transform, so that deep notches do not wrap around in time.
fn shortest(level: &[f64; BINS]) -> Vec<Complex<f64>> {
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
    spectrum
}

/// The first `taps` samples of what has this spectrum, with a soft end
fn shorten(mut spectrum: Vec<Complex<f64>>, taps: usize) -> Vec<f64> {
    let from = RealFftPlanner::<f64>::new().plan_fft_inverse(LONG);
    let mut time = vec![0.0; LONG];
    let scale = 1.0 / LONG as f64;
    // Real signals have no imaginary part at the ends, rounding may leave a trace.
    spectrum[0].im = 0.0;
    spectrum[LONG / 2].im = 0.0;
    from.process(&mut spectrum, &mut time).expect("sizes match");
    time.truncate(taps);
    for (i, t) in time.iter_mut().enumerate() {
        let left = (taps - i) as f64 / 32.0;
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
    fn colour_goes_and_sides_and_back_stay() {
        let mut plain = Head::load("H8").unwrap();
        plain.mirror();
        let tuned = |emphasis: f64| {
            let mut h = plain.clone();
            h.neutralise(emphasis, 1.0);
            h
        };
        let (flat, more) = (tuned(0.0), tuned(0.5));
        let both = |h: &Head, a: usize, b: usize| power(&h.ring[a / STEP], b);
        for b in 0..BINS {
            for a in [0, 30, 60, 90, 270, 300] {
                assert!(both(&flat, a, b).abs() < 1e-9, "{a} degrees, bin {b}");
            }
            for a in (0..360).step_by(STEP) {
                let side = |h: &Head| h.ring[a / STEP][0].level[b] - h.ring[a / STEP][1].level[b];
                assert!((side(&plain) - side(&more)).abs() < 1e-9, "the side changed at {a} degrees");
            }
        }
        // What makes the back sound like the back is still there.
        let difference = |h: &Head| (20..80).map(|b| (both(h, 150, b) - both(h, 30, b)).abs()).sum::<f64>() / 60.0;
        let [raw, kept, larger] = [&plain, &flat, &more].map(difference);
        println!("{raw} {kept} {larger} dB between front and back");
        assert!(kept > raw * 0.6 && larger > kept * 1.2);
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
