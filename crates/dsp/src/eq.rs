//! Parametric equaliser: second order sections after the Audio EQ Cookbook by Robert Bristow-Johnson.
//! State and coefficients are f64, because low bands at high sample rates lose precision in f32.
use crate::db;
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const BANDS: usize = 10;
/// The bands plus the bass, voice and treble sliders.
pub const SECTIONS: usize = BANDS + 3;
/// Seconds to fade from one set of bands to the next, so that moving a slider does not click.
const FADE: f64 = 0.02;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[serde(rename = "peakingEQ")]
    Peak,
    #[serde(rename = "lowShelving")]
    LowShelf,
    #[serde(rename = "highShelving")]
    HighShelf,
    #[serde(rename = "lowPass")]
    LowPass,
    #[serde(rename = "highPass")]
    HighPass,
    #[serde(rename = "notchFilter")]
    Notch,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub enabled: bool,
    #[serde(rename = "qFactor")]
    pub q: f64,
    pub frequency: f64,
    pub gain: f64,
    #[serde(rename = "type")]
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    b: [f64; 3],
    a: [f64; 2],
}

impl Section {
    /// `None` when the band changes nothing.
    pub fn new(band: &Band, rate: f64) -> Option<Self> {
        use Kind::*;
        if !band.enabled || (band.gain == 0.0 && matches!(band.kind, Peak | LowShelf | HighShelf)) {
            return None;
        }
        // The formulas break down at half the sample rate, and a preset may ask for 20 kHz at any rate.
        let w = TAU * band.frequency.clamp(1.0, rate * 0.49) / rate;
        let (s, c) = w.sin_cos();
        let alpha = s / (2.0 * band.q.max(0.05));
        let g = db(band.gain / 2.0); // square root of the linear gain
        let r = 2.0 * g.sqrt() * alpha;
        let (b, a) = match band.kind {
            Peak => ([1.0 + alpha * g, -2.0 * c, 1.0 - alpha * g], [1.0 + alpha / g, -2.0 * c, 1.0 - alpha / g]),
            LowShelf => (
                [
                    g * (g + 1.0 - (g - 1.0) * c + r),
                    2.0 * g * (g - 1.0 - (g + 1.0) * c),
                    g * (g + 1.0 - (g - 1.0) * c - r),
                ],
                [g + 1.0 + (g - 1.0) * c + r, -2.0 * (g - 1.0 + (g + 1.0) * c), g + 1.0 + (g - 1.0) * c - r],
            ),
            HighShelf => (
                [
                    g * (g + 1.0 + (g - 1.0) * c + r),
                    -2.0 * g * (g - 1.0 + (g + 1.0) * c),
                    g * (g + 1.0 + (g - 1.0) * c - r),
                ],
                [g + 1.0 - (g - 1.0) * c + r, 2.0 * (g - 1.0 - (g + 1.0) * c), g + 1.0 - (g - 1.0) * c - r],
            ),
            LowPass => ([(1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha]),
            HighPass => ([(1.0 + c) / 2.0, -1.0 - c, (1.0 + c) / 2.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha]),
            Notch => ([1.0, -2.0 * c, 1.0], [1.0 + alpha, -2.0 * c, 1.0 - alpha]),
        };
        Some(Self {
            b: b.map(|x| x / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
        })
    }

    /// Gain in dB at a frequency, straight from the transfer function. Also what the curve in the window shows.
    pub fn response(&self, frequency: f64, rate: f64) -> f64 {
        let w = TAU * frequency / rate;
        let part = |k: [f64; 3]| {
            let re = k[0] + k[1] * w.cos() + k[2] * (2.0 * w).cos();
            let im = k[1] * w.sin() + k[2] * (2.0 * w).sin();
            re * re + im * im
        };
        10.0 * (part(self.b) / part([1.0, self.a[0], self.a[1]])).log10()
    }

    #[inline(always)]
    fn run<const C: usize>(&self, z: &mut [[f64; C]; 2], x: [f64; C]) -> [f64; C] {
        let mut y = x;
        for c in 0..C {
            y[c] = self.b[0] * x[c] + z[0][c];
            z[0][c] = self.b[1] * x[c] - self.a[0] * y[c] + z[1][c];
            z[1][c] = self.b[2] * x[c] - self.a[1] * y[c];
        }
        y
    }
}

pub fn response(bands: &[Band], frequency: f64, rate: f64) -> f64 {
    bands
        .iter()
        .filter_map(|b| Section::new(b, rate))
        .map(|s| s.response(frequency, rate))
        .sum()
}

/// One set of sections with its state for every channel. Fixed size, so nothing is allocated while sound runs.
#[derive(Clone)]
struct Bank<const C: usize> {
    sections: [Option<Section>; SECTIONS],
    /// All channels go through a section together, which the compiler turns into vector code.
    state: [[[f64; C]; 2]; SECTIONS],
}

impl<const C: usize> Bank<C> {
    fn new(bands: &[Band], rate: f64) -> Self {
        let mut sections = [None; SECTIONS];
        for (s, b) in sections.iter_mut().zip(bands) {
            *s = Section::new(b, rate);
        }
        Self {
            sections,
            state: [[[0.0; C]; 2]; SECTIONS],
        }
    }

    #[inline(always)]
    fn run(&mut self, mut x: [f64; C]) -> [f64; C] {
        for (s, z) in self.sections.iter().zip(&mut self.state) {
            if let Some(s) = s {
                x = s.run(z, x);
            }
        }
        x
    }

    /// Decaying to denormal numbers would cost far more CPU than real sound. That takes longer than any buffer.
    fn settle(&mut self) {
        for z in self.state.iter_mut().flatten().flatten() {
            if z.abs() < 1e-30 {
                *z = 0.0;
            }
        }
    }
}

/// Equaliser for `C` channels. New bands fade in while the old ones keep running.
pub struct Equalizer<const C: usize> {
    now: Bank<C>,
    next: Option<(Bank<C>, f64)>,
    waiting: Option<Bank<C>>,
    rate: f64,
}

impl<const C: usize> Equalizer<C> {
    pub fn new(bands: &[Band], rate: f64) -> Self {
        Self {
            now: Bank::new(bands, rate),
            next: None,
            waiting: None,
            rate,
        }
    }

    /// A change during a fade waits for its end. Only the newest one counts.
    pub fn set(&mut self, bands: &[Band]) {
        let bank = Bank::new(bands, self.rate);
        if self.next.is_some() {
            self.waiting = Some(bank);
        } else if bank.sections != self.now.sections {
            self.next = Some((bank, 0.0));
        }
    }

    pub fn process(&mut self, frames: &mut [[f32; C]]) {
        for f in frames {
            let x = f.map(|x| x as f64);
            let mut y = self.now.run(x);
            if let Some((bank, t)) = &mut self.next {
                let new = bank.run(x);
                for c in 0..C {
                    y[c] += (new[c] - y[c]) * *t;
                }
            }
            *f = y.map(|y| y as f32);
            if let Some((_, t)) = &mut self.next {
                *t += 1.0 / (FADE * self.rate);
                if *t >= 1.0 {
                    self.now = self.next.take().expect("checked above").0;
                    self.next = self.waiting.take().filter(|b| b.sections != self.now.sections).map(|b| (b, 0.0));
                }
            }
        }
        self.now.settle();
        if let Some((bank, _)) = &mut self.next {
            bank.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    fn band(kind: Kind, frequency: f64, gain: f64, q: f64) -> Band {
        Band {
            enabled: true,
            q,
            frequency,
            gain,
            kind,
        }
    }

    #[test]
    fn known_points_of_each_shape() {
        let r = 48000.0;
        let at = |k, f, g, q, x| response(&[band(k, f, g, q)], x, r);
        let near = |a: f64, b: f64| assert!((a - b).abs() < 1e-6, "{a} should be {b}");
        near(at(Kind::Peak, 1000.0, 6.0, FRAC_1_SQRT_2, 1000.0), 6.0);
        near(at(Kind::LowShelf, 200.0, -5.0, FRAC_1_SQRT_2, 1e-3), -5.0);
        near(at(Kind::LowShelf, 200.0, -5.0, FRAC_1_SQRT_2, 200.0), -2.5);
        near(at(Kind::HighShelf, 5000.0, 4.0, FRAC_1_SQRT_2, 23999.999), 4.0);
        near(at(Kind::HighShelf, 5000.0, 4.0, FRAC_1_SQRT_2, 5000.0), 2.0);
        // At the corner of a low or high pass the gain is Q itself.
        near(at(Kind::LowPass, 3000.0, 0.0, 0.5, 3000.0), 20.0 * 0.5f64.log10());
        near(at(Kind::HighPass, 80.0, 0.0, 2.0, 80.0), 20.0 * 2f64.log10());
        assert!(at(Kind::Notch, 1000.0, 0.0, 5.0, 1000.0) < -200.0);
    }

    /// Runs an impulse through the real processing and compares its spectrum with the formula.
    #[test]
    fn processing_matches_the_formula() {
        for rate in [48000.0, 96000.0] {
            let bands = [
                band(Kind::HighPass, 30.0, 0.0, FRAC_1_SQRT_2),
                band(Kind::LowShelf, 120.0, 4.0, FRAC_1_SQRT_2),
                band(Kind::Peak, 1000.0, -7.5, 3.0),
                band(Kind::Peak, 3500.0, 5.0, 1.4),
                band(Kind::HighShelf, 9000.0, -3.0, FRAC_1_SQRT_2),
                band(Kind::Peak, 20000.0, 6.0, FRAC_1_SQRT_2),
            ];
            let mut eq = Equalizer::<2>::new(&bands, rate);
            let mut x = vec![[0f32; 2]; rate as usize];
            x[0] = [1.0, 0.5];
            eq.process(&mut x);
            for f in [20.0, 60.0, 200.0, 1000.0, 1200.0, 3500.0, 8000.0, 16000.0, 20000.0] {
                for (c, scale) in [(0, 1.0), (1, 0.5)] {
                    let (mut re, mut im) = (0.0, 0.0);
                    for (i, s) in x.iter().enumerate() {
                        let (sin, cos) = (TAU * f * i as f64 / rate).sin_cos();
                        re += s[c] as f64 * cos;
                        im -= s[c] as f64 * sin;
                    }
                    let got = 20.0 * (re.hypot(im) / scale).log10();
                    let want = response(&bands, f, rate);
                    assert!((got - want).abs() < 0.001, "{f} Hz at {rate}: {got} dB, formula {want} dB");
                }
            }
        }
    }

    #[test]
    fn nothing_changes_when_every_band_is_flat() {
        let mut eq = Equalizer::<2>::new(&[band(Kind::Peak, 1000.0, 0.0, 1.0); BANDS], 48000.0);
        let mut x: Vec<[f32; 2]> = (0..1000).map(|i| [(i as f32 * 0.37).sin(), (i as f32 * 0.11).cos()]).collect();
        let y = x.clone();
        eq.process(&mut x);
        assert_eq!(x, y);
    }

    #[test]
    fn changing_bands_does_not_click() {
        let rate = 48000.0;
        let tone = |i: usize| (TAU * 200.0 * i as f64 / rate).sin() as f32 * 0.25;
        let mut eq = Equalizer::<1>::new(&[], rate);
        let mut x: Vec<[f32; 1]> = (0..9600).map(|i| [tone(i)]).collect();
        for (n, block) in x.chunks_mut(480).enumerate() {
            // Every block, much faster than the fade, like dragging a slider
            if n >= 3 {
                eq.set(&[band(Kind::Peak, 200.0, if n % 2 == 0 { 12.0 } else { -12.0 }, 0.7)]);
            }
            eq.process(block);
        }
        let step = x.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max);
        // The steepest slope of the tone at +12 dB, plus a little for the fade
        assert!(step < 0.25 * 4.0 * (TAU * 200.0 / rate) as f32 * 1.1, "step {step}");
    }

    #[test]
    fn extreme_bands_stay_stable() {
        for kind in [Kind::Peak, Kind::LowShelf, Kind::HighShelf, Kind::LowPass, Kind::HighPass, Kind::Notch] {
            for f in [20.0, 20000.0, 30000.0] {
                for gain in [-12.0, 12.0] {
                    for q in [0.5, 10.0] {
                        // Both poles inside the unit circle: every ringing dies out, however slowly.
                        let [a1, a2] = Section::new(&band(kind, f, gain, q), 48000.0).unwrap().a;
                        assert!(a2.abs() < 1.0 && a1.abs() < 1.0 + a2, "{kind:?} {f} {gain} {q}");
                    }
                }
            }
        }
    }
}
