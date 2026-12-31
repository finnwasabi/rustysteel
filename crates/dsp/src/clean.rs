//! AI noise cancelling: the sound around the network in `net.rs`.
//!
//! The network works on windows of 20 ms, one every 10 ms. Putting the windows back together the usual way makes the sound
//! 20 ms late. Here the part of a window that is played ends 300 samples before its end, with a short cross-fade to the next
//! one: 16.25 ms, for a PESQ of 2.90 instead of 2.96 (100 more samples would go: 2.82, below that it falls apart).
use crate::net::{Net, Output, State, BINS, ERB, ORDER};
use realfft::{num_complex::Complex32, ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::{Arc, OnceLock};

const SIZE: usize = 960;
/// Samples from one window to the next. Sound goes in and comes out in blocks of this size.
pub const HOP: usize = SIZE / 2;
const FREQS: usize = SIZE / 2 + 1;
/// Samples at the end of a window that are never played, because the window is too weak there
const TAIL: usize = 180;
const FADE: usize = 120;
/// How much later the sound is than the end of the block it came in with
pub const LATE: usize = TAIL + FADE;
/// Memory of the running means: one second
const KEEP: f32 = 0.990_049_8;
/// Below this there is nothing to clean, for example while nobody talks in a chat.
const SILENCE: f32 = 1e-7;

/// Loaded when first used, then shared by all channels.
fn net() -> Arc<Net> {
    static NET: OnceLock<Arc<Net>> = OnceLock::new();
    NET.get_or_init(Arc::default).clone()
}

/// The weights that `warm` went through
static WARM: OnceLock<Arc<Net>> = OnceLock::new();

/// Works on one block, for whoever is about to turn this on. The first one has to fetch all weights from the disk, which takes
/// longer than the audio thread has.
pub fn warm() {
    WARM.get_or_init(|| {
        let mut c = Cleaner::<1>::default();
        c.process(&[[0.1]; HOP], 0.0, |x| _ = std::hint::black_box(x));
        c.net
    });
}

/// All `N` channels get the same treatment, decided from their mean.
pub struct Cleaner<const N: usize> {
    net: Arc<Net>,
    state: State,
    forward: Arc<dyn RealToComplex<f32>>,
    back: Arc<dyn ComplexToReal<f32>>,
    window: [f32; SIZE],
    /// What makes the parts of neighbouring windows add up to the sound that went in
    unwindow: [f32; SIZE],
    /// Loudness band of each frequency, and the number of frequencies in each band
    band: [u8; FREQS],
    width: [f32; ERB],
    sound: [[f32; SIZE]; N],
    filled: usize,
    end: [[f32; FADE]; N],
    past: [[[Complex32; BINS]; ORDER]; N],
    erb_mean: [f32; ERB],
    spec_mean: [f32; BINS],
    freqs: Vec<Complex32>,
    time: Vec<f32>,
    scratch: Vec<Complex32>,
}

/// Widths of the bands, as in libDF: equal steps on the scale of the ear, at least two frequencies each.
fn widths() -> [usize; ERB] {
    const K: f32 = 24.7 * 9.265;
    let step = 9.265 * (24_000.0 / K).ln_1p() / ERB as f32;
    let (mut before, mut over) = (0, 0);
    let mut out = std::array::from_fn(|i| {
        let to = (K * (((i + 1) as f32 * step / 9.265).exp() - 1.0) / 50.0).round() as i32;
        let n = to - before - over;
        before = to;
        over = (2 - n).max(0);
        n.max(2) as usize
    });
    out[ERB - 1] += FREQS - out.iter().sum::<usize>();
    out
}

impl<const N: usize> Default for Cleaner<N> {
    fn default() -> Self {
        use std::f32::consts::{FRAC_PI_2, PI};
        let mut planner = RealFftPlanner::new();
        let (forward, back) = (planner.plan_fft_forward(SIZE), planner.plan_fft_inverse(SIZE));
        let window: [f32; SIZE] = std::array::from_fn(|n| (FRAC_PI_2 * (PI * (n as f32 + 0.5) / SIZE as f32).sin().powi(2)).sin());
        let rise = |n: usize| (FRAC_PI_2 * (n as f32 + 0.5) / FADE as f32).sin().powi(2);
        let to = SIZE - TAIL;
        let unwindow = std::array::from_fn(|n| {
            let share = match n {
                n if n + HOP + FADE < to || n >= to => 0.0,
                n if n + HOP < to => rise(n + HOP + FADE - to),
                n if n + FADE < to => 1.0,
                n => 1.0 - rise(n + FADE - to),
            };
            share / window[n]
        });
        let widths = widths();
        let mut band = [0; FREQS];
        let mut at = 0;
        for (i, w) in widths.iter().enumerate() {
            band[at..at + w].fill(i as u8);
            at += w;
        }
        let mut c = Self {
            net: net(),
            state: State::default(),
            window,
            unwindow,
            band,
            width: widths.map(|w| w as f32),
            sound: [[0.0; SIZE]; N],
            filled: 0,
            end: [[0.0; FADE]; N],
            past: [[[Complex32::ZERO; BINS]; ORDER]; N],
            erb_mean: [0.0; ERB],
            spec_mean: [0.0; BINS],
            freqs: vec![Complex32::ZERO; FREQS],
            time: vec![0.0; SIZE],
            scratch: vec![Complex32::ZERO; forward.get_scratch_len().max(back.get_scratch_len())],
            forward,
            back,
        };
        c.reset();
        c
    }
}

impl<const N: usize> Cleaner<N> {
    /// Forgets all sound.
    pub fn reset(&mut self) {
        self.state.reset();
        self.sound = [[0.0; SIZE]; N];
        self.filled = 0;
        self.end = [[0.0; FADE]; N];
        self.past = [[[Complex32::ZERO; BINS]; ORDER]; N];
        // Where the running means started when the network was trained
        self.erb_mean = std::array::from_fn(|i| -60.0 - 30.0 * i as f32 / (ERB - 1) as f32);
        self.spec_mean = std::array::from_fn(|i| 1e-3 - 9e-4 * i as f32 / (BINS - 1) as f32);
    }

    pub(crate) fn pending(&self) -> usize {
        self.filled
    }

    /// Takes any number of frames, and gives blocks of `HOP` whenever one is ready. `rest` is the share of the
    /// original that stays in, as a gain.
    pub fn process(&mut self, input: &[[f32; N]], rest: f32, mut out: impl FnMut(&[[f32; N]; HOP])) {
        let mut input = input;
        while !input.is_empty() {
            let (now, later) = input.split_at(input.len().min(HOP - self.filled));
            input = later;
            for f in now {
                for (s, x) in self.sound.iter_mut().zip(f) {
                    s[HOP + self.filled] = *x;
                }
                self.filled += 1;
            }
            if self.filled == HOP {
                self.filled = 0;
                out(&self.block(rest));
                for s in &mut self.sound {
                    s.copy_within(HOP.., 0);
                }
            }
        }
    }

    fn block(&mut self, rest: f32) -> [[f32; N]; HOP] {
        let mut out = [[0.0; N]; HOP];
        let loud = self.sound.as_flattened().iter().any(|x| x.abs() > SILENCE);
        if !loud {
            for (o, i) in out.iter_mut().zip(0..FADE) {
                *o = std::array::from_fn(|c| self.end[c][i]);
            }
            self.end = [[0.0; FADE]; N];
            // The filter still moves forward when we skip a silent window.
            for past in &mut self.past {
                past.rotate_left(1);
                past[ORDER - 1].fill(Complex32::ZERO);
            }
            return out;
        }
        for i in 0..SIZE {
            self.time[i] = self.sound.iter().map(|s| s[i]).sum::<f32>() / N as f32 * self.window[i];
        }
        self.analyse();
        let todo = self.decide();
        for c in 0..N {
            if N > 1 {
                for i in 0..SIZE {
                    self.time[i] = self.sound[c][i] * self.window[i];
                }
                self.analyse();
            }
            self.apply(c, &todo, rest);
            // Sound that is real has nothing imaginary at both ends. A length that fits is the only other condition.
            self.freqs[0].im = 0.0;
            self.freqs[FREQS - 1].im = 0.0;
            let _ = self.back.process_with_scratch(&mut self.freqs, &mut self.time, &mut self.scratch);
            for (y, w) in self.time.iter_mut().zip(&self.unwindow) {
                *y *= w;
            }
            let part = &self.time[SIZE - TAIL - HOP - FADE..SIZE - TAIL];
            for (o, x) in out.iter_mut().zip(part) {
                o[c] = *x;
            }
            for (o, x) in out.iter_mut().zip(&self.end[c]) {
                o[c] += x;
            }
            self.end[c].copy_from_slice(&part[HOP..]);
        }
        out
    }

    /// `time` to `freqs`, scaled like the network wants it.
    fn analyse(&mut self) {
        let _ = self.forward.process_with_scratch(&mut self.time, &mut self.freqs, &mut self.scratch);
        for x in &mut self.freqs {
            *x /= SIZE as f32;
        }
    }

    fn decide(&mut self) -> Output {
        let mut erb = [0.0; ERB];
        for (x, b) in self.freqs.iter().zip(&self.band) {
            erb[*b as usize] += x.norm_sqr();
        }
        for ((e, w), mean) in erb.iter_mut().zip(&self.width).zip(&mut self.erb_mean) {
            let db = 10.0 * (*e / w + 1e-10).log10();
            *mean = db * (1.0 - KEEP) + *mean * KEEP;
            *e = (db - *mean) / 40.0;
        }
        let mut spec = [[0.0; BINS]; 2];
        for (i, (x, mean)) in self.freqs.iter().zip(&mut self.spec_mean).enumerate() {
            *mean = x.norm() * (1.0 - KEEP) + *mean * KEEP;
            let scale = 1.0 / mean.max(1e-20).sqrt();
            spec[0][i] = x.re * scale;
            spec[1][i] = x.im * scale;
        }
        self.state.step(&self.net, &erb, &spec)
    }

    fn apply(&mut self, c: usize, todo: &Output, rest: f32) {
        let past = &mut self.past[c];
        past.rotate_left(1);
        past[ORDER - 1].copy_from_slice(&self.freqs[..BINS]);
        for (i, x) in self.freqs.iter_mut().enumerate() {
            let y = if i < BINS {
                let w = todo.filters[i].as_chunks::<2>().0.iter();
                past.iter().zip(w).map(|(p, w)| p[i] * Complex32::new(w[0], w[1])).sum()
            } else {
                *x * todo.gains[self.band[i] as usize]
            };
            *x = y * (1.0 - rest) + *x * rest;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<const N: usize>(x: &[[f32; N]], rest: f32, size: usize) -> Vec<[f32; N]> {
        let mut c = Cleaner::<N>::default();
        let mut y = vec![];
        for x in x.chunks(size) {
            c.process(x, rest, |b| y.extend_from_slice(b));
        }
        y
    }

    fn noise(n: usize) -> Vec<[f32; 1]> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [((s >> 8) as f32 / 8_388_608.0 - 1.0) * 0.05]
            })
            .collect()
    }

    #[test]
    fn leaving_everything_in_gives_the_same_sound_later() {
        let x = noise(48_000);
        let y = run(&x, 1.0, 333);
        assert_eq!(y.len(), 48_000);
        for i in 0..48_000 - LATE {
            assert!((y[i + LATE][0] - x[i][0]).abs() < 1e-5, "at {i}");
        }
    }

    #[test]
    fn steady_noise_goes_away_on_both_channels() {
        let x: Vec<[f32; 2]> = noise(48_000 * 4).iter().map(|v| [v[0], v[0] * 0.5]).collect();
        let y = run(&x, 0.0, 480);
        for c in 0..2 {
            let power = |x: &[[f32; 2]]| x[96_000..].iter().map(|v| v[c] * v[c]).sum::<f32>();
            let db = 10.0 * (power(&x) / power(&y).max(1e-12)).log10();
            assert!(db > 25.0, "only {db} dB on channel {c}");
        }
    }

    /// Nothing else calls `warm`, so this fails when the settings do not.
    #[test]
    fn settings_with_ai_warm_the_weights_that_everybody_uses() {
        let off = r#"{"enabled":false,"value":0}"#;
        let band = r#"{"enabled":false,"qFactor":1,"frequency":100,"gain":0,"type":"peakingEQ"}"#;
        let bands: Vec<_> = (1..=10).map(|i| format!(r#""filter{i}":{band}"#)).collect();
        let preset = format!(
            r#"{{"noiseReductionState":{off},"impactNoiseReductionState":{off},"noiseCancelingState":{{"enabled":true,"value":0.9}},
            "noiseGateState":{off},"automaticNoiseGateState":{off},"volumeStabilizerState":{off},"acousticEchoCancelingState":false,
            "parametricEQ":{{"enabled":false,{}}},"globalEnableState":true}}"#,
            bands.join(",")
        );
        crate::voice::Settings::new(&serde_json::from_str(&preset).unwrap());
        let warm = WARM.get().expect("nobody warmed them");
        assert!(Arc::ptr_eq(warm, &Cleaner::<1>::default().net) && Arc::ptr_eq(warm, &Cleaner::<2>::default().net));
    }

    #[test]
    fn silence_ages_the_filter_history() {
        let mut c = Cleaner::<1>::default();
        let voice: [[f32; 1]; HOP] = std::array::from_fn(|i| [(i as f32 * std::f32::consts::TAU / 240.0).sin() * 0.8]);
        for _ in 0..50 {
            c.process(&voice, 0.004, |_| {});
        }
        c.process(&[[0.0]; HOP * (ORDER + 1)], 0.004, |_| {});
        let mut peak = 0.0f32;
        c.process(&[[1e-6]; HOP], 0.004, |block| {
            for [v] in block {
                peak = peak.max(v.abs());
            }
        });
        println!("peak after silence: {peak}");
        assert!(peak < 1e-4, "old voice returned at {peak}");
    }

    #[test]
    fn silence_stays_silence() {
        let mut x = noise(9600);
        x.resize(48_000, [0.0]);
        assert!(run(&x, 0.0, 480)[9600 + 2 * SIZE..].iter().all(|v| v[0] == 0.0));
    }
}
