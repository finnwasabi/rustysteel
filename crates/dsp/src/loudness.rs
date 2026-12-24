//! Loudness of a whole recording as EBU R128 and ITU-R BS.1770 measure it, and the gain that makes recordings equally loud.
use crate::{
    db,
    polish::{lufs, Ear},
};

/// Loudness that sites and chats are used to, in LUFS
pub const TARGET: f64 = -14.0;
/// More would only bring up noise.
const MOST: f64 = 9.0;
/// Highest peak between the samples too. AAC adds about half a dB, and then it is still below -1 dBTP.
const TOP: f64 = -1.5;
/// Holding peaks down makes everything quieter. Up to this much more gain makes up for it, or shots would sound flat.
const EXTRA: f64 = 3.0;
/// A smaller difference cannot be heard, so the sound stays as it is.
const NEAR: f64 = 0.5;
/// What is quieter than this is not a part of the sound, says the standard.
const GATE: f64 = -70.0;
/// What is quieter as a whole is no sound that anybody wants louder.
const SILENT: f64 = -55.0;

/// Frames in a piece of 100 ms. Four of them, one after the other, count as one loudness.
const PIECE: usize = 4800;
/// Frames that share one peak and one gain, 1 ms
const STEP: usize = 48;
/// Steps before and after a peak in which the gain is down already, or still
const AROUND: usize = 5;
/// Points between two samples at which peaks are looked for, and samples that each one is made of
const BETWEEN: usize = 3;
const TAPS: usize = 12;

/// Hears a recording from its start to its end.
pub struct Listener {
    ears: [Ear; 2],
    sum: f64,
    count: usize,
    pieces: Vec<f64>,
    /// The last samples of each side
    last: [[f32; TAPS]; 2],
    points: [[f32; TAPS]; BETWEEN],
    peak: f32,
    peaks: Vec<f32>,
}

impl Default for Listener {
    fn default() -> Self {
        // The sound between samples: a sinc under a Hann window
        let point = |i: usize| {
            let mut taps: [f32; TAPS] = std::array::from_fn(|n| {
                let x = n as f64 - (TAPS / 2 - 1) as f64 - (i + 1) as f64 / (BETWEEN + 1) as f64;
                let pi = std::f64::consts::PI;
                ((pi * x).sin() / (pi * x) * (0.5 + 0.5 * (pi * x / (TAPS / 2) as f64).cos())) as f32
            });
            let all: f32 = taps.iter().sum();
            taps.iter_mut().for_each(|t| *t /= all);
            taps
        };
        Self {
            ears: Default::default(),
            sum: 0.0,
            count: 0,
            pieces: vec![],
            last: [[0.0; TAPS]; 2],
            points: std::array::from_fn(point),
            peak: 0.0,
            peaks: vec![],
        }
    }
}

impl Listener {
    pub fn add(&mut self, frames: &[[f32; 2]]) {
        for f in frames {
            for (side, x) in f.iter().enumerate() {
                self.sum += self.ears[side].step(*x).powi(2);
                let last = &mut self.last[side];
                last.copy_within(1.., 0);
                last[TAPS - 1] = *x;
                self.peak = self.peak.max(x.abs());
                for p in &self.points {
                    let v: f32 = p.iter().zip(&*last).map(|(a, b)| a * b).sum();
                    self.peak = self.peak.max(v.abs());
                }
            }
            self.count += 1;
            if self.count.is_multiple_of(STEP) {
                self.peaks.push(std::mem::take(&mut self.peak));
            }
            if self.count.is_multiple_of(PIECE) {
                self.pieces.push(std::mem::take(&mut self.sum) / PIECE as f64);
            }
        }
    }

    /// Integrated loudness in LUFS. `None` for silence.
    pub fn loudness(&self) -> Option<f64> {
        integrated(&self.pieces).or_else(|| {
            // Shorter than the standard knows
            let power = (self.pieces.iter().sum::<f64>() * PIECE as f64 + self.sum) / self.count as f64;
            (self.pieces.len() < 4 && lufs(power) > GATE).then(|| lufs(power))
        })
    }

    /// The same after a gain, from the mean of the gain in every piece
    fn after(&self, gain: &Gain) -> Option<f64> {
        let power = |g: &[f32]| g.iter().map(|g| (*g as f64).powi(2)).sum::<f64>() / g.len() as f64;
        let steps = gain.0.chunks(PIECE / STEP).map(power);
        integrated(&self.pieces.iter().zip(steps).map(|(p, g)| p * g).collect::<Vec<_>>())
    }

    /// Highest peak in dB of full scale, with what lies between the samples
    pub fn peak(&self) -> f64 {
        20.0 * (self.peaks.iter().fold(self.peak, |a, p| a.max(*p)) as f64 + 1e-9).log10()
    }

    /// The gain that makes this as loud as everything else, or `None` when it should stay as it is.
    pub fn even(&self) -> Option<Gain> {
        let now = self.loudness().filter(|l| *l > SILENT)?;
        let change = (TARGET - now).min(MOST);
        if change.abs() < NEAR && self.peak() <= TOP + NEAR {
            return None;
        }
        let peaks = || self.peaks.iter().copied().chain([self.peak]);
        let gain = |by: f64| Gain::new(peaks(), db(by) as f32, db(TOP) as f32);
        let most = (change + EXTRA).min(MOST).max(change);
        let (mut by, mut g) = (change, gain(change));
        for _ in 0..4 {
            let short = self.after(&g).map_or(0.0, |l| now + change - l);
            by = (by + short).clamp(change, most);
            g = gain(by);
        }
        Some(g)
    }
}

/// Mean of the pieces that count. `None` for silence, or when there are too few.
fn integrated(pieces: &[f64]) -> Option<f64> {
    let four: Vec<f64> = pieces.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let above = |gate: f64| {
        let (sum, n) = four.iter().filter(|p| lufs(**p) > gate).fold((0.0, 0), |(s, n), p| (s + p, n + 1));
        (n > 0).then(|| lufs(sum / n as f64))
    };
    above(above(GATE)? - 10.0)
}

/// One gain for everything, lower for a moment around peaks that would be too high
#[derive(Debug, Clone)]
pub struct Gain(Vec<f32>);

impl Gain {
    fn new(peaks: impl Iterator<Item = f32>, gain: f32, top: f32) -> Self {
        let most: Vec<f32> = peaks.map(|p| gain.min(top / p.max(1e-9))).collect();
        // Back up within about 100 ms
        let mut now = gain;
        let low: Vec<f32> = (0..most.len())
            .map(|i| {
                let near = &most[i.saturating_sub(AROUND)..(i + AROUND + 1).min(most.len())];
                now = near.iter().copied().fold(now + (gain - now) * 0.02, f32::min);
                now
            })
            .collect();
        // The mean of what is low enough for all steps around is low enough too, and does not click.
        const HALF: usize = AROUND / 2;
        let smooth = |i: usize| {
            let near = &low[i.saturating_sub(HALF)..(i + HALF + 1).min(low.len())];
            near.iter().sum::<f32>() / near.len() as f32
        };
        Self((0..low.len()).map(smooth).collect())
    }

    /// Changes sound that starts at this frame of the recording.
    pub fn apply(&self, at: usize, frames: &mut [[f32; 2]]) {
        let step = |i: usize| self.0.get(i).or(self.0.last()).copied().unwrap_or(1.0);
        for (i, f) in frames.iter_mut().enumerate() {
            let (n, part) = ((at + i) / STEP, ((at + i) % STEP) as f32 / STEP as f32);
            let (a, b) = (step(n), step(n + 1));
            f.iter_mut().for_each(|x| *x *= a + (b - a) * part);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    fn tone(seconds: f64, hertz: f64, level: f64, phase: f64) -> Vec<[f32; 2]> {
        let one = |i| (db(level) * (TAU * (hertz * i as f64 / 48_000.0 + phase)).sin()) as f32;
        (0..(seconds * 48_000.0) as usize).map(|i| [one(i); 2]).collect()
    }

    fn heard(x: &[[f32; 2]]) -> Listener {
        let mut l = Listener::default();
        // In uneven pieces, as it may come
        x.chunks(1000).for_each(|c| l.add(c));
        l
    }

    fn evened(x: &[[f32; 2]]) -> Vec<[f32; 2]> {
        let (gain, mut y) = (heard(x).even().unwrap(), x.to_vec());
        for (i, c) in y.chunks_mut(777).enumerate() {
            gain.apply(i * 777, c);
        }
        y
    }

    #[test]
    fn loudness_is_the_one_of_the_standard() {
        // EBU Tech 3341, cases 1 to 5: a tone of 1 kHz on both sides
        let parts = |p: &[(f64, f64)]| {
            heard(&p.iter().flat_map(|(s, l)| tone(*s, 1000.0, *l, 0.0)).collect::<Vec<_>>())
                .loudness()
                .unwrap()
        };
        assert!((parts(&[(20.0, -23.0)]) + 23.0).abs() < 0.1);
        assert!((parts(&[(20.0, -33.0)]) + 33.0).abs() < 0.1);
        assert!((parts(&[(10.0, -36.0), (60.0, -23.0), (10.0, -36.0)]) + 23.0).abs() < 0.1);
        assert!((parts(&[(10.0, -72.0), (10.0, -36.0), (60.0, -23.0), (10.0, -36.0), (10.0, -72.0)]) + 23.0).abs() < 0.1);
        assert!((parts(&[(20.0, -26.0), (20.1, -20.0), (20.0, -26.0)]) + 23.0).abs() < 0.1);
    }

    #[test]
    fn peaks_between_samples_are_found() {
        // Tech 3341, case 16: every sample is 3 dB below the real peak.
        let x = tone(1.0, 12_000.0, -6.0, 0.125);
        assert!(x[1000..2000].iter().all(|f| f[0].abs() < db(-9.0) as f32));
        let peak = heard(&x[..]).peak();
        assert!((-6.4..=-5.8).contains(&peak), "{peak}");
    }

    #[test]
    fn everything_gets_equally_loud() {
        for level in [-22.0, -18.0, -10.0, -4.0] {
            let y = heard(&evened(&tone(5.0, 1000.0, level, 0.0)));
            assert!((y.loudness().unwrap() - TARGET).abs() < 0.1, "{level}");
        }
        // Not more than the most
        let y = heard(&evened(&tone(5.0, 1000.0, -40.0, 0.0)));
        assert!((y.loudness().unwrap() + 40.0 - MOST).abs() < 0.1);
    }

    #[test]
    fn what_is_good_or_silent_stays() {
        assert!(heard(&tone(5.0, 1000.0, -14.2, 0.0)).even().is_none());
        assert!(heard(&tone(5.0, 1000.0, -65.0, 0.0)).even().is_none());
        assert!(heard(&[[0.0; 2]; 100_000]).even().is_none());
        assert!(heard(&[]).even().is_none());
        assert_eq!(heard(&[[0.0; 2]; 100_000]).loudness(), None);
    }

    #[test]
    fn shots_do_not_break() {
        // A quiet clip with a short loud shot in each second, one of them at its very end
        let mut x = tone(5.0, 300.0, -26.0, 0.0);
        for at in [500, 48_000, 96_100, 144_000, 239_900] {
            for (f, b) in x[at..].iter_mut().zip(tone(0.002, 1800.0, 2.0, 0.1)) {
                *f = b;
            }
        }
        let y = evened(&x);
        assert!(heard(&x).peak() > 1.9);
        let peak = heard(&y).peak();
        assert!((-2.5..=TOP + 0.05).contains(&peak), "{peak}");
        // Half a second later nothing is left of it.
        let ratio = y[72_010][0] / x[72_010][0];
        let full = y[90_010][0] / x[90_010][0];
        assert!((ratio / full - 1.0).abs() < 0.01, "{ratio} {full}");
        assert!(full > 1.5);
    }
}
