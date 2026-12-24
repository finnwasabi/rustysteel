//! Loudness: smart volume for one channel, and the limiter that keeps the mix below full scale.
use std::sync::OnceLock;

const RATE: f64 = 48_000.0;

/// Smart volume: brings quiet and loud sound to the same loudness, slowly enough not to be heard as pumping.
/// Our own tuning: Sonar names three loudness settings, but not what they do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    /// Wanted loudness in dB, as the mean square of the louder ear, bass left out
    pub level: f64,
    /// How much of the difference to `level` is taken away, from 0 to 1
    pub amount: f64,
}

/// Frames between two decisions.
const STEP: usize = 64;
/// Below this there is only noise or a pause, and the gain stays where it is.
const GATE: f64 = -55.0;
const MOST: f64 = 12.0;

pub struct Leveler {
    low: [f64; 2],
    square: [f64; 2],
    /// dB
    gain: f64,
    /// Linear gain now and its change per frame
    now: f64,
    slope: f64,
    count: usize,
}

impl Default for Leveler {
    fn default() -> Self {
        Self {
            low: [0.0; 2],
            square: [0.0; 2],
            gain: 0.0,
            now: 1.0,
            slope: 0.0,
            count: 0,
        }
    }
}

impl Leveler {
    /// Nothing to do: switched off, and faded back to no change.
    pub fn idle(&self, target: Option<Target>) -> bool {
        target.is_none() && self.gain == 0.0 && self.now == 1.0
    }

    /// Silence comes out of silence, and nothing changes meanwhile.
    pub fn at_rest(&self, target: Option<Target>) -> bool {
        self.idle(target) || target.is_some() && self.slope == 0.0 && self.low == [0.0; 2] && self.square == [0.0; 2]
    }

    /// `slider` is the volume in dB that the sound already went through. Without it, turning a channel down would be undone.
    pub fn process(&mut self, frames: &mut [[f32; 2]], target: Option<Target>, slider: f64) {
        const LOW: f64 = 0.0196; // one pole at 150 Hz
        const SLOW: f64 = 1.0 / (0.4 * RATE);
        for f in frames {
            for (c, x) in f.iter_mut().enumerate() {
                let v = *x as f64;
                self.low[c] += (v - self.low[c]) * LOW;
                self.square[c] += ((v - self.low[c]).powi(2) - self.square[c]) * SLOW;
                *x = (v * self.now) as f32;
            }
            self.now += self.slope;
            self.count += 1;
            if self.count == STEP {
                self.count = 0;
                self.decide(target, slider);
            }
        }
    }

    fn decide(&mut self, target: Option<Target>, slider: f64) {
        // After minutes of silence these would become denormal numbers, which cost far more time than real sound.
        for v in self.low.iter_mut().chain(&mut self.square) {
            if v.abs() < 1e-30 {
                *v = 0.0;
            }
        }
        let level = 10.0 * self.square[0].max(self.square[1]).max(1e-20).log10() - slider;
        let wanted = match target {
            None => 0.0,
            Some(_) if level < GATE => self.gain,
            Some(t) => ((t.level - level) * t.amount).clamp(-MOST, MOST),
        };
        // Loud sound is turned down fast, quiet sound is turned up slowly.
        let seconds = if target.is_none() || wanted < self.gain { 0.15 } else { 3.0 };
        self.gain += (wanted - self.gain) * (STEP as f64 / RATE / seconds);
        if target.is_none() && self.gain.abs() < 0.01 {
            self.gain = 0.0;
        }
        let goal = crate::db(self.gain);
        self.slope = (goal - self.now) / STEP as f64;
        // Steps too small for `now` to follow would go on for ever, and silence would never be at rest.
        if (self.now - goal).abs() < 1e-9 {
            (self.now, self.slope) = (goal, 0.0);
        }
    }
}

/// Frames the limiter looks ahead, 1.5 ms. This is also how much later the sound comes out.
pub const AHEAD: usize = 72;
const CEILING: f32 = 0.98;

/// Frames after the last peak before the sound may get louder again, 15 ms. Longer than half a wave of bass, or the volume
/// would go up and down within each wave, and that is distortion.
const HOLD: usize = 720;
/// Samples around the place where the wave between two samples is worked out
const NEAR: usize = 12;
/// Frames for the volume to go down. The rest of `AHEAD` is for looking between samples.
const RAMP: usize = AHEAD - NEAR / 2;

/// The wave at a quarter, half and three quarters of the way between the two samples in the middle
fn between(x: &[f32; NEAR]) -> [f32; 3] {
    static TABLE: OnceLock<[[f32; NEAR]; 3]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        [0.25, 0.5, 0.75].map(|part| {
            use std::f64::consts::PI;
            let t: [f64; NEAR] = std::array::from_fn(|i| {
                let x = i as f64 - (NEAR / 2 - 1) as f64 - part;
                (PI * x).sin() / (PI * x) * (0.5 + 0.5 * (PI * x / (NEAR / 2 + 1) as f64).cos())
            });
            let sum: f64 = t.iter().sum();
            t.map(|v| (v / sum) as f32)
        })
    });
    table.map(|t| t.iter().zip(x).map(|(t, x)| t * x).sum())
}

/// Peak limiter that never lets a sample past the ceiling, nor the wave between two samples, and leaves everything below it
/// untouched.
pub struct Limiter {
    sound: [[f32; 2]; AHEAD],
    /// Gain each of the frames in `sound` needs
    need: [f32; AHEAD],
    /// The same after the hold and the release, averaged over the window
    held: [f32; AHEAD],
    release: f32,
    hold: usize,
    /// Frames in a row that needed nothing and got nothing
    calm: usize,
    at: usize,
}

impl Default for Limiter {
    fn default() -> Self {
        between(&[0.0; NEAR]); // makes the table here and not on the audio thread
        Self {
            sound: [[0.0; 2]; AHEAD],
            need: [1.0; AHEAD],
            held: [1.0; AHEAD],
            release: 1.0,
            hold: 0,
            calm: AHEAD,
            at: 0,
        }
    }
}

impl Limiter {
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        // The wave can only get far above its samples when they are loud themselves.
        const LOUD: f32 = CEILING / 2.0;
        for f in frames {
            let mut peak = f[0].abs().max(f[1].abs());
            let old = std::mem::replace(&mut self.sound[self.at], *f);
            if peak > LOUD {
                let near: [[f32; 2]; NEAR] = std::array::from_fn(|i| self.sound[(self.at + AHEAD + 1 - NEAR + i) % AHEAD]);
                let ears = [near.map(|x| x[0]), near.map(|x| x[1])];
                peak = ears.iter().flat_map(between).fold(peak, |m, v| m.max(v.abs()));
            }
            if peak <= CEILING && self.calm >= AHEAD {
                // `need` and `held` are all ones already.
                self.at = (self.at + 1) % AHEAD;
                *f = old;
                continue;
            }
            self.need[self.at] = if peak > CEILING { CEILING / peak } else { 1.0 };
            let least = self.need.iter().fold(1f32, |a, b| a.min(*b));
            if least <= self.release && least < 1.0 {
                self.release = least;
                self.hold = HOLD;
            } else if self.hold > 0 {
                self.hold -= 1;
            } else {
                // Rises back within about 50 ms, but never above what a frame still in the window needs.
                self.release = (self.release + (1.0 - self.release) * (1.0 / (0.05 * RATE as f32))).min(least);
                if self.release > 0.999 {
                    self.release = least;
                }
            }
            self.held[self.at] = self.release;
            self.calm = if self.release == 1.0 { self.calm + 1 } else { 0 };
            // The mean over the window gives a smooth ramp that has arrived when the peak comes out.
            let before: f32 = (1..=AHEAD - RAMP).map(|i| self.held[(self.at + i) % AHEAD]).sum();
            let gain = (self.held.iter().sum::<f32>() - before) / RAMP as f32;
            self.at = (self.at + 1) % AHEAD;
            *f = [old[0] * gain, old[1] * gain];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(level: f32, n: usize) -> Vec<[f32; 2]> {
        (0..n).map(|i| [(i as f32 * 0.13).sin() * level; 2]).collect()
    }

    fn loudness(x: &[[f32; 2]]) -> f64 {
        10.0 * (x.iter().map(|f| (f[0] as f64).powi(2)).sum::<f64>() / x.len() as f64).log10()
    }

    #[test]
    fn quiet_and_loud_sound_end_up_alike_whatever_the_slider() {
        let t = Some(Target { level: -23.0, amount: 1.0 });
        for (level, slider) in [(0.05, 0.0), (0.2, 0.0), (0.05 * 0.25, -12.04)] {
            let mut l = Leveler::default();
            let mut x = tone(level, 48000 * 20);
            l.process(&mut x, t, slider);
            let got = loudness(&x[48000 * 18..]) - slider;
            assert!((got + 23.0).abs() < 0.3, "{level} at {slider}: {got}");
        }
    }

    #[test]
    fn half_the_amount_leaves_half_the_difference() {
        let after = |level: f32| {
            let mut x = tone(level, 48000 * 20);
            Leveler::default().process(&mut x, Some(Target { level: -23.0, amount: 0.5 }), 0.0);
            loudness(&x[48000 * 18..])
        };
        let difference = after(0.2) - after(0.05);
        assert!((difference - 6.02).abs() < 0.3, "{difference}");
    }

    #[test]
    fn noise_in_a_pause_is_not_turned_up() {
        let mut l = Leveler::default();
        let mut x = tone(0.0005, 48000 * 20);
        let y = x.clone();
        l.process(&mut x, Some(Target { level: -23.0, amount: 1.0 }), 0.0);
        assert_eq!(x, y);
    }

    #[test]
    fn switched_off_it_becomes_exactly_nothing() {
        let mut l = Leveler::default();
        l.process(&mut tone(0.5, 48000), Some(Target { level: -30.0, amount: 1.0 }), 0.0);
        assert!(!l.idle(None));
        l.process(&mut tone(0.5, 48000 * 3), None, 0.0);
        assert!(l.idle(None));
    }

    #[test]
    fn silence_comes_to_rest_while_switched_on() {
        let t = Some(Target { level: -23.0, amount: 0.5 });
        for i in 0..10 {
            let mut l = Leveler::default();
            l.process(&mut tone(0.05 + 0.05 * i as f32, 48000 + 4800 * i), t, 0.0);
            assert!(!l.at_rest(t));
            l.process(&mut vec![[0.0; 2]; 48000 * 60], t, 0.0);
            assert!(l.at_rest(t), "run {i}: {} per frame", l.slope);
        }
    }

    /// Highest point of the wave between the samples, eight times as fine
    fn true_peak(x: &[[f32; 2]]) -> f64 {
        use std::f64::consts::PI;
        let mut most = 0f64;
        for i in 32..x.len() - 32 {
            if x[i][0].abs() < 0.5 {
                continue;
            }
            for p in 0..8 {
                let v: f64 = (-31..=32i64)
                    .map(|k| {
                        let t = k as f64 - p as f64 / 8.0;
                        let s = if t == 0.0 { 1.0 } else { (PI * t).sin() / (PI * t) };
                        x[(i as i64 + k) as usize][0] as f64 * s * (0.5 + 0.5 * (PI * t / 33.0).cos())
                    })
                    .sum();
                most = most.max(v.abs());
            }
        }
        most
    }

    /// Everything but the first tone, against it
    fn distortion(x: &[[f32; 2]], hertz: f64) -> f64 {
        let w = std::f64::consts::TAU * hertz / RATE;
        let (mut s, mut c, mut all) = (0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let v = v[0] as f64;
            s += v * (w * i as f64).sin();
            c += v * (w * i as f64).cos();
            all += v * v;
        }
        let tone = (s * s + c * c) * 2.0 / x.len() as f64;
        10.0 * ((all - tone).max(1e-20) / tone).log10()
    }

    fn sine(hertz: f64, level: f64, phase: f64) -> Vec<[f32; 2]> {
        let at = |i: usize| (std::f64::consts::TAU * hertz * i as f64 / RATE + phase).sin() * level;
        (0..48000).map(|i| [at(i) as f32; 2]).collect()
    }

    #[test]
    fn limiter_sees_peaks_between_samples() {
        // The first one has all its samples at 0.92.
        for (hertz, level, phase) in [(12000.0, 1.3, 0.785), (8000.0, 1.3, 0.52), (15000.0, 1.2, 0.3), (997.0, 2.0, 0.0)] {
            let mut x = sine(hertz, level, phase);
            Limiter::default().process(&mut x);
            let peak = true_peak(&x[24000..26000]);
            assert!((0.95..0.99).contains(&peak), "{hertz} Hz: {peak}");
        }
    }

    #[test]
    fn limiter_turns_bass_down_without_bending_it() {
        for hertz in [40.0, 60.0, 100.0, 1000.0] {
            let mut x = sine(hertz, 1.96, 0.0);
            Limiter::default().process(&mut x);
            let off = distortion(&x[24000..48000], hertz);
            assert!(off < -100.0, "{hertz} Hz: {off} dB");
        }
    }

    #[test]
    fn silence_does_not_end_in_denormal_numbers() {
        let t = Some(Target { level: -23.0, amount: 1.0 });
        let mut l = Leveler::default();
        l.process(&mut tone(0.2, 4800), t, 0.0);
        l.process(&mut vec![[0.0; 2]; 48000 * 60], t, 0.0);
        assert_eq!((l.low, l.square), ([0.0; 2], [0.0; 2]));
    }

    #[test]
    fn limiter_holds_the_ceiling_and_passes_the_rest_unchanged() {
        let mut x = tone(0.5, 48000);
        for (i, f) in x.iter_mut().enumerate() {
            if (20000..22000).contains(&i) || i == 30000 {
                *f = [f[0] * 5.0 + 1.0, f[1]];
            }
        }
        let y = x.clone();
        let mut l = Limiter::default();
        for b in x.chunks_mut(311) {
            l.process(b);
        }
        assert!(x.iter().flatten().all(|v| v.abs() <= CEILING * 1.0001));
        for i in (AHEAD..19900).chain(47000..48000) {
            assert_eq!(x[i], y[i - AHEAD]);
        }
        let step = |x: &[[f32; 2]]| x.windows(2).map(|w| (w[1][1] - w[0][1]).abs()).fold(0f32, f32::max);
        assert!(step(&x) <= step(&y) * 1.05, "the other ear must not click");
    }
}
