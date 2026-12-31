//! Noise reduction without a network, for when the AI is off: steady noise, and short knocks like key presses.
//! Windows of 512 samples every 128, but only the last 256 are played, so the sound is 5.3 ms late.
use realfft::{num_complex::Complex32, ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::Arc;

const SIZE: usize = 512;
pub const HOP: usize = 128;
const FREQS: usize = SIZE / 2 + 1;
const PLAYED: usize = 2 * HOP;
/// How much later the sound is than the end of the block it came in with
pub const LATE: usize = PLAYED - HOP;
/// Most that is taken away with the slider at the end, in dB. Sonar does not say what its sliders mean.
const MOST: f32 = 24.0;
const MOST_KNOCK: f32 = 30.0;

/// Steady noise is what never goes away: the lowest level of the last 1.2 s or so.
const LOOKS: usize = 4;
const LOOK: usize = 110;
/// First frequency that counts as treble, 3 kHz
const TREBLE: usize = 32;

pub struct Reducer<const N: usize> {
    forward: Arc<dyn RealToComplex<f32>>,
    back: Arc<dyn ComplexToReal<f32>>,
    window: [f32; SIZE],
    unwindow: [f32; PLAYED],
    sound: [[f32; SIZE]; N],
    filled: usize,
    end: [[f32; HOP]; N],
    freqs: Vec<Complex32>,
    time: Vec<f32>,
    scratch: Vec<Complex32>,
    noise: Noise,
    knock: Knock,
}

/// Estimate of the steady noise, and from it the gain of each frequency
struct Noise {
    smooth: [f32; FREQS],
    least: [[f32; FREQS]; LOOKS],
    now: [f32; FREQS],
    count: usize,
    floor: [f32; FREQS],
    /// Power of the clean sound one step ago
    clean: [f32; FREQS],
    seen: usize,
}

/// Finds sound that jumps up in the treble within one or two steps. Speech needs several times longer.
struct Knock {
    /// Level that each frequency may have at once
    allowed: [f32; FREQS],
    /// The same two steps ago, before the knock began to show
    before: [[f32; FREQS]; 2],
    treble: [f32; 3],
    left: usize,
    /// Most power of the voice range while the knock passes through the window
    start: f32,
    /// Power of the lower voice range, smoothed, and its slowly rising minimum
    voice: f32,
    pause: f32,
}

impl<const N: usize> Default for Reducer<N> {
    fn default() -> Self {
        use std::f32::consts::{FRAC_PI_2, PI};
        let mut planner = RealFftPlanner::new();
        let (forward, back) = (planner.plan_fft_forward(SIZE), planner.plan_fft_inverse(SIZE));
        let long = (SIZE - HOP) as f32;
        let window = std::array::from_fn(|n| {
            if n < SIZE - HOP {
                (FRAC_PI_2 * (n as f32 + 0.5) / long).sin()
            } else {
                (FRAC_PI_2 * ((n - (SIZE - HOP)) as f32 + 0.5) / HOP as f32).cos()
            }
        });
        let unwindow = std::array::from_fn(|n| (PI * (n as f32 + 0.5) / PLAYED as f32).sin().powi(2) / window[SIZE - PLAYED + n]);
        Self {
            window,
            unwindow,
            sound: [[0.0; SIZE]; N],
            filled: 0,
            end: [[0.0; HOP]; N],
            freqs: vec![Complex32::ZERO; FREQS],
            time: vec![0.0; SIZE],
            scratch: vec![Complex32::ZERO; forward.get_scratch_len().max(back.get_scratch_len())],
            forward,
            back,
            noise: Noise::new(),
            knock: Knock::new(),
        }
    }
}

impl<const N: usize> Reducer<N> {
    /// Forgets all sound.
    pub fn reset(&mut self) {
        self.sound = [[0.0; SIZE]; N];
        self.filled = 0;
        self.end = [[0.0; HOP]; N];
        self.noise = Noise::new();
        self.knock = Knock::new();
    }

    pub(crate) fn pending(&self) -> usize {
        self.filled
    }

    /// Takes any number of frames, and gives blocks of `HOP` whenever one is ready. Both amounts go from 0 to 1.
    pub fn process(&mut self, input: &[[f32; N]], steady: f32, knock: f32, mut out: impl FnMut(&[[f32; N]; HOP])) {
        for f in input {
            for (s, x) in self.sound.iter_mut().zip(f) {
                s[SIZE - HOP + self.filled] = *x;
            }
            self.filled += 1;
            if self.filled == HOP {
                self.filled = 0;
                out(&self.block(steady, knock));
                for s in &mut self.sound {
                    s.copy_within(HOP.., 0);
                }
            }
        }
    }

    fn block(&mut self, steady: f32, knock: f32) -> [[f32; N]; HOP] {
        let mean = |s: &[[f32; SIZE]; N], i: usize| s.iter().map(|s| s[i]).sum::<f32>() / N as f32;
        for i in 0..SIZE {
            self.time[i] = mean(&self.sound, i) * self.window[i];
        }
        let _ = self.forward.process_with_scratch(&mut self.time, &mut self.freqs, &mut self.scratch);
        let power: [f32; FREQS] = std::array::from_fn(|i| self.freqs[i].norm_sqr() + 1e-12);
        let mut gain = self.noise.gains(&power, steady);
        self.knock.limit(&power, knock, &mut gain);
        let mut out = [[0.0; N]; HOP];
        for c in 0..N {
            if N > 1 {
                for i in 0..SIZE {
                    self.time[i] = self.sound[c][i] * self.window[i];
                }
                let _ = self.forward.process_with_scratch(&mut self.time, &mut self.freqs, &mut self.scratch);
            }
            for (x, g) in self.freqs.iter_mut().zip(&gain) {
                *x *= g / SIZE as f32;
            }
            self.freqs[0].im = 0.0;
            self.freqs[FREQS - 1].im = 0.0;
            let _ = self.back.process_with_scratch(&mut self.freqs, &mut self.time, &mut self.scratch);
            let played = &self.time[SIZE - PLAYED..];
            for i in 0..HOP {
                out[i][c] = self.end[c][i] + played[i] * self.unwindow[i];
                self.end[c][i] = played[HOP + i] * self.unwindow[HOP + i];
            }
        }
        out
    }
}

impl Noise {
    fn new() -> Self {
        Self {
            smooth: [0.0; FREQS],
            least: [[f32::MAX; FREQS]; LOOKS],
            now: [f32::MAX; FREQS],
            count: 0,
            floor: [0.0; FREQS],
            clean: [0.0; FREQS],
            seen: 0,
        }
    }

    fn gains(&mut self, power: &[f32; FREQS], amount: f32) -> [f32; FREQS] {
        self.seen += 1;
        let keep = (1.0 - 1.0 / self.seen as f32).min(0.92);
        for i in 0..FREQS {
            let near = (power[i.max(1) - 1] + 2.0 * power[i] + power[(i + 1).min(FREQS - 1)]) / 4.0;
            self.smooth[i] = self.smooth[i] * keep + near * (1.0 - keep);
            if self.seen > 12 {
                self.now[i] = self.now[i].min(self.smooth[i]);
            }
        }
        self.count += 1;
        if self.count == LOOK {
            self.count = 0;
            self.least.rotate_left(1);
            self.least[LOOKS - 1] = self.now;
            self.now = [f32::MAX; FREQS];
        }
        let lowest = crate::db(-(MOST * amount) as f64) as f32;
        std::array::from_fn(|i| {
            let least = self.least.iter().fold(self.now[i], |m, l| m.min(l[i]));
            if least == f32::MAX {
                return 1.0;
            }
            // The lowest of many looks is lower than the mean. Where only noise is, its mean is followed directly.
            let quiet = self.smooth[i] < 3.5 * least;
            if quiet {
                let speed = if self.floor[i] == 0.0 { 1.0 } else { 0.03 };
                self.floor[i] += (power[i].min(6.0 * least) - self.floor[i]) * speed;
            }
            let floor = self.floor[i].clamp(1.2 * least, 3.0 * least);
            // How far the sound is above the noise, mostly as it was one step ago. This keeps the rest from tinkling.
            let now = (power[i] / floor - 1.0).max(0.0);
            let ratio = (0.96 * self.clean[i] / floor + 0.04 * now).max(0.003);
            let gain = ratio / (1.0 + ratio);
            self.clean[i] = gain * gain * power[i];
            gain.max(lowest)
        })
    }
}

impl Knock {
    fn new() -> Self {
        Self {
            allowed: [1e-6; FREQS],
            before: [[1e-6; FREQS]; 2],
            treble: [1e-6; 3],
            left: 0,
            start: 0.0,
            voice: 0.0,
            pause: 1.0,
        }
    }

    fn limit(&mut self, power: &[f32; FREQS], amount: f32, gain: &mut [f32; FREQS]) {
        let treble: f32 = power[TREBLE..].iter().sum();
        let bass: f32 = power[2..TREBLE].iter().sum();
        // Vowels ring on for longer than any knock. While somebody talks, only a knock much louder in the treble than the
        // voice counts, because a "t" or a "k" is a knock too.
        let talking = self.voice > 8.0 * self.pause;
        let share = if talking { 8.0 } else { 0.25 };
        // At least 10 dB up in 5 to 8 ms, and with much treble. The start of a vowel is mostly bass.
        if treble > 10.0 * self.treble[0] && treble > share * bass && treble > 1e-3 {
            if self.left == 0 {
                self.allowed = self.before[0];
                self.start = 0.0;
            }
            self.left = 24; // 64 ms
        }
        if self.left > 20 {
            self.start = self.start.max(bass);
        } else if self.left > 0 && bass > self.start {
            // After a key the voice range goes down, after a "p", "t" or "s" the vowel comes. Holding that back would
            // swallow the start of the word.
            self.left = 0;
        }
        self.before = [self.before[1], self.allowed];
        self.treble.rotate_left(1);
        self.treble[2] = treble + 1e-6;
        let lowest = crate::db(-(MOST_KNOCK * amount) as f64) as f32;
        // While a knock lasts, every frequency may rise only 0.8 dB per step, so an "s" is back after some 40 ms.
        self.left = self.left.saturating_sub(1);
        let rise = if self.left > 0 { 1.2 } else { f32::MAX };
        let mut bass = 0.0;
        for i in 0..FREQS {
            let may = (self.allowed[i] * rise).min(1e9);
            let kept = power[i].min(may);
            self.allowed[i] = kept.max(self.allowed[i] * 0.8).max(1e-7);
            if (2..TREBLE).contains(&i) {
                bass += kept;
            }
            if amount > 0.0 && power[i] > 2.0 * may {
                gain[i] *= (may / power[i]).sqrt().max(lowest);
            }
        }
        self.voice += (bass - self.voice) * 0.05;
        self.pause = (self.pause * 1.003 + 1e-9).min(self.voice + 1e-4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn noise(n: usize, level: f32) -> Vec<[f32; 1]> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [((s >> 8) as f32 / 8_388_608.0 - 1.0) * level]
            })
            .collect()
    }

    fn run(x: &[[f32; 1]], steady: f32, knock: f32) -> Vec<[f32; 1]> {
        let mut y = vec![];
        let mut r = Reducer::<1>::default();
        for x in x.chunks(333) {
            r.process(x, steady, knock, |b| y.extend_from_slice(b));
        }
        y
    }

    fn level(x: &[[f32; 1]]) -> f32 {
        10.0 * (x.iter().map(|v| v[0] * v[0]).sum::<f32>() / x.len() as f32).max(1e-20).log10()
    }

    #[test]
    fn nothing_to_do_gives_the_same_sound_later() {
        let x = noise(48_000, 0.1);
        let y = run(&x, 0.0, 0.0);
        for i in 0..y.len() - LATE {
            assert!((y[i + LATE][0] - x[i][0]).abs() < 1e-5, "at {i}");
        }
    }

    #[test]
    fn steady_noise_goes_down_by_the_amount_and_a_tone_stays() {
        let mut x = noise(48_000 * 6, 0.01);
        for (i, v) in x.iter_mut().enumerate().skip(48_000 * 4) {
            v[0] += (i as f32 * 0.1).sin() * 0.1;
        }
        let y = run(&x, 1.0, 0.0);
        let part = |v: &[[f32; 1]], from: usize| level(&v[from * 48_000..(from + 1) * 48_000]);
        let down = part(&x, 3) - part(&y, 3);
        assert!((18.0..26.0).contains(&down), "noise went down by {down} dB");
        let tone = |v: &[[f32; 1]]| level(&v[48_000 * 4 + 5_000..48_000 * 5]);
        let lost = tone(&x) - tone(&y);
        assert!(lost.abs() < 0.5, "the tone lost {lost} dB");
    }

    #[test]
    fn a_knock_goes_and_a_vowel_stays() {
        let mut x = noise(48_000 * 3, 0.0005);
        let n = noise(1000, 0.3);
        for (i, v) in n.iter().enumerate() {
            x[48_000 + i][0] += v[0] * (-(i as f32) / 200.0).exp();
        }
        for i in 0..24_000 {
            // Many harmonics of 150 Hz that come in within 10 ms
            let t = i as f32 / 48_000.0;
            let v: f32 = (1..20).map(|h| (std::f32::consts::TAU * 150.0 * h as f32 * t).sin() / h as f32).sum();
            x[96_000 + i][0] += v * 0.05 * (t * 100.0).min(1.0);
        }
        let y = run(&x, 0.0, 1.0);
        let part = |v: &[[f32; 1]], from: usize, n: usize| level(&v[from..from + n]);
        let knock = part(&x, 48_000, 1500) - part(&y, 48_000, 1500);
        assert!(knock > 15.0, "the knock went down by only {knock} dB");
        let vowel = part(&x, 96_000, 24_000) - part(&y, 96_000, 24_000);
        assert!(vowel.abs() < 0.5, "the vowel lost {vowel} dB");
    }

    /// A "p" or a "t": a click, and 15 ms later a vowel that comes up within 5 ms
    #[test]
    fn the_vowel_after_a_click_stays() {
        let mut x = noise(48_000 * 2, 0.0005);
        for (i, v) in noise(96, 0.3).iter().enumerate() {
            x[48_000 + i][0] += v[0];
        }
        let start = 48_000 + 720;
        for i in 0..24_000 {
            let t = i as f32 / 48_000.0;
            let v: f32 = (1..20).map(|h| (std::f32::consts::TAU * 150.0 * h as f32 * t).sin() / h as f32).sum();
            x[start + i][0] += v * 0.05 * (t * 200.0).min(1.0);
        }
        let (with, without) = (run(&x, 0.0, 1.0), run(&x, 0.0, 0.0));
        let part = |v: &[[f32; 1]], from: usize| level(&v[from..from + 960]);
        let click = part(&without, 48_000) - part(&with, 48_000);
        let lost = part(&without, start) - part(&with, start);
        println!("click {click:.1} dB, start of the vowel {lost:.1} dB");
        assert!(lost < 1.0, "the start of the vowel lost {lost} dB");
    }
}
