//! Loudness: smart volume for one channel, and the limiter that keeps the mix below full scale.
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
        if self.gain == 0.0 && (self.now - 1.0).abs() < 1e-9 {
            (self.now, self.slope) = (1.0, 0.0);
        }
    }
}

/// Frames the limiter looks ahead, 1.5 ms. This is also how much later the sound comes out.
pub const AHEAD: usize = 72;
const CEILING: f32 = 0.98;

/// Peak limiter that never lets a sample past the ceiling and leaves everything below it untouched.
pub struct Limiter {
    sound: [[f32; 2]; AHEAD],
    /// Gain each of the frames in `sound` needs
    need: [f32; AHEAD],
    /// The same after the hold and the release, averaged over the window
    held: [f32; AHEAD],
    release: f32,
    at: usize,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            sound: [[0.0; 2]; AHEAD],
            need: [1.0; AHEAD],
            held: [1.0; AHEAD],
            release: 1.0,
            at: 0,
        }
    }
}

impl Limiter {
    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        for f in frames {
            let peak = f[0].abs().max(f[1].abs());
            let old = std::mem::replace(&mut self.sound[self.at], *f);
            self.need[self.at] = if peak > CEILING { CEILING / peak } else { 1.0 };
            // Rises back within about 50 ms, but never above what a frame still in the window needs.
            self.release += (1.0 - self.release) * (1.0 / (0.05 * RATE as f32));
            if self.release > 0.999 {
                self.release = 1.0;
            }
            let quiet = self.release == 1.0 && peak <= CEILING;
            if !quiet {
                let least = self.need.iter().fold(1f32, |a, b| a.min(*b));
                self.release = self.release.min(least);
            }
            self.held[self.at] = self.release;
            self.at = (self.at + 1) % AHEAD;
            // The mean over the window gives a smooth ramp that has arrived when the peak comes out.
            let gain = if quiet && self.held.iter().all(|h| *h == 1.0) {
                1.0
            } else {
                self.held.iter().sum::<f32>() / AHEAD as f32
            };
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
