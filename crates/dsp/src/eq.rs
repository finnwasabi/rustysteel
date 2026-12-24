//! Parametric equaliser: second order sections with the shapes of the Audio EQ Cookbook by Robert Bristow-Johnson.
//! Its own way from the analogue filter to a digital one squeezes everything into the space below half the sample rate:
//! 6 dB at 16 kHz came out up to 3 dB wrong around 20 kHz. So the poles are taken over as they are, and the zeros are chosen to
//! give the right level at 0 Hz, at the frequency of the band and at half the sample rate, after Martin Vicanek,
//! "Matched Second Order Digital Filters" (2016).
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
        let q = band.q.max(0.05);
        if band.kind == Notch {
            let (alpha, c) = (w.sin() / (2.0 * q), w.cos());
            let a0 = 1.0 + alpha;
            return Some(Self {
                b: [1.0 / a0, -2.0 * c / a0, 1.0 / a0],
                a: [-2.0 * c / a0, (1.0 - alpha) / a0],
            });
        }
        // A cut is the inverse of a boost, or the other way round, whichever has its poles further from the limit.
        let turned = matches!(band.kind, Peak | LowShelf) && band.gain < 0.0 || band.kind == HighShelf && band.gain > 0.0;
        let gain = if turned { -band.gain } else { band.gain };
        let shape = Shape::new(band.kind, gain, q);
        let s = shape.digital(w);
        if !turned {
            return Some(s);
        }
        let k = 1.0 / s.b[0];
        Some(Self {
            b: [k, s.a[0] * k, s.a[1] * k],
            a: [s.b[1] * k, s.b[2] * k],
        })
    }

    /// For filters whose coefficients are known. `a` starts after the 1.
    pub(crate) const fn raw(b: [f64; 3], a: [f64; 2]) -> Self {
        Self { b, a }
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
    pub(crate) fn run<const C: usize>(&self, z: &mut [[f64; C]; 2], x: [f64; C]) -> [f64; C] {
        let mut y = x;
        for c in 0..C {
            y[c] = self.b[0] * x[c] + z[0][c];
            z[0][c] = self.b[1] * x[c] - self.a[0] * y[c] + z[1][c];
            z[1][c] = self.b[2] * x[c] - self.a[1] * y[c];
        }
        y
    }
}

/// Analogue filter, with 1 as the frequency of the band: numerator and denominator, constant first
struct Shape {
    b: [f64; 3],
    a: [f64; 3],
}

impl Shape {
    fn new(kind: Kind, gain: f64, q: f64) -> Self {
        let g = db(gain / 2.0); // square root of the linear gain
        let r = g.sqrt() / q;
        let (b, a) = match kind {
            Kind::Peak => ([1.0, g / q, 1.0], [1.0, 1.0 / (g * q), 1.0]),
            Kind::LowShelf => ([g * g, g * r, g], [1.0, r, g]),
            Kind::HighShelf => ([g, g * r, g * g], [g, r, 1.0]),
            Kind::LowPass => ([1.0, 0.0, 0.0], [1.0, 1.0 / q, 1.0]),
            Kind::HighPass => ([0.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]),
            Kind::Notch => ([1.0, 0.0, 1.0], [1.0, 1.0 / q, 1.0]),
        };
        Self { b, a }
    }

    /// Power at `x` times the frequency of the band
    fn power(&self, x: f64) -> f64 {
        let part = |k: &[f64; 3]| (k[0] - k[2] * x * x).powi(2) + (k[1] * x).powi(2);
        part(&self.b) / part(&self.a)
    }

    /// `w`: frequency of the band, where half the sample rate is pi
    fn digital(&self, w: f64) -> Section {
        let pole = w * (self.a[0] / self.a[2]).sqrt();
        let damping = self.a[1] / (2.0 * (self.a[0] * self.a[2]).sqrt());
        let e = (-damping * pole).exp();
        let ring = (1.0 - damping * damping).abs().sqrt() * pole;
        let a = [-2.0 * e * if damping <= 1.0 { ring.cos() } else { ring.cosh() }, e * e];
        let high = (w / 2.0).sin().powi(2);
        let low = 1.0 - high;
        let mid = 4.0 * low * high;
        let ends = [(1.0 + a[0] + a[1]).powi(2), (1.0 - a[0] + a[1]).powi(2)];
        let here = self.power(1.0) * (ends[0] * low + ends[1] * high - 4.0 * a[1] * mid);
        if self.b[0] == 0.0 {
            // A high pass falls by 12 dB in every octave, so both zeros are at 0 Hz.
            let k = here.sqrt() / (4.0 * high);
            return Section { b: [k, -2.0 * k, k], a };
        }
        let sums = [self.power(0.0) * ends[0], self.power(std::f64::consts::PI / w) * ends[1]].map(f64::sqrt);
        let rest = (here - sums[0].powi(2) * low - sums[1].powi(2) * high) / mid;
        let half = (sums[0] + sums[1]) / 2.0;
        let first = (half + (half * half + rest).max(0.0).sqrt()) / 2.0;
        Section {
            b: [first, (sums[0] - sums[1]) / 2.0, -rest / (4.0 * first)],
            a,
        }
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

    /// Goes on from where the bands before were. Starting from silence would ring, for longer than the fade in the bass.
    fn after(mut self, before: &Self) -> Self {
        for (i, z) in self.state.iter_mut().enumerate() {
            // A band that does nothing has nothing to go on from. What it kept would come out as a thump once it is used again.
            if self.sections[i].is_some() && before.sections[i].is_some() {
                *z = before.state[i];
            }
        }
        self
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
            self.next = Some((bank.after(&self.now), 0.0));
        }
    }

    /// True when sound passes unchanged.
    pub fn idle(&self) -> bool {
        self.next.is_none() && self.now.sections.iter().all(|s| s.is_none())
    }

    /// Silence comes out of silence, and nothing changes meanwhile.
    pub fn at_rest(&self) -> bool {
        self.next.is_none() && self.now.state.iter().flatten().flatten().all(|z| *z == 0.0)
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
                    let other = self.waiting.take().filter(|b| b.sections != self.now.sections);
                    self.next = other.map(|b| (b.after(&self.now), 0.0));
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
        near(at(Kind::HighShelf, 1.0, 4.0, FRAC_1_SQRT_2, 23999.999), 4.0);
        near(at(Kind::HighShelf, 5000.0, 4.0, FRAC_1_SQRT_2, 5000.0), 2.0);
        // At the corner of a low or high pass the gain is Q itself.
        near(at(Kind::LowPass, 3000.0, 0.0, 0.5, 3000.0), 20.0 * 0.5f64.log10());
        near(at(Kind::HighPass, 80.0, 0.0, 2.0, 80.0), 20.0 * 2f64.log10());
        assert!(at(Kind::Notch, 1000.0, 0.0, 5.0, 1000.0) < -200.0);
    }

    /// The usual way with the bilinear transform, to compare with
    fn cookbook(kind: Kind, f: f64, gain: f64, q: f64, rate: f64) -> Section {
        let k = 1.0 / (std::f64::consts::PI * f / rate).tan();
        let s = Shape::new(kind, gain, q);
        let part = |x: &[f64; 3]| {
            let (one, two) = (x[1] * k, x[2] * k * k);
            [x[0] + one + two, 2.0 * (x[0] - two), x[0] - one + two]
        };
        let (b, a) = (part(&s.b), part(&s.a));
        Section {
            b: b.map(|x| x / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
        }
    }

    #[test]
    fn shapes_are_the_analogue_ones_up_to_20_khz() {
        for rate in [44100.0, 48000.0, 96000.0] {
            for kind in [Kind::Peak, Kind::LowShelf, Kind::HighShelf, Kind::LowPass, Kind::HighPass] {
                for f in [31.25, 1000.0, 4000.0, 8000.0, 11000.0, 16000.0] {
                    let usual = [-12.0, 3.0, 6.0, 12.0].map(|gain| (gain, FRAC_1_SQRT_2));
                    for (gain, q) in usual.into_iter().chain([(6.0, 0.5), (6.0, 1.4)]) {
                        let shape = Shape::new(kind, gain, q);
                        let off = |s: &Section| {
                            (0..200)
                                .map(|i| 20.0 * 1000f64.powf(i as f64 / 199.0))
                                .map(|hz| (hz, 10.0 * shape.power(hz / f).log10()))
                                .filter(|(_, want)| *want > -30.0) // the far end of a low or high pass
                                .map(|(hz, want)| (s.response(hz, rate) - want).abs())
                                .fold(0.0, f64::max)
                        };
                        let ours = off(&Section::new(&band(kind, f, gain, q), rate).unwrap());
                        let usual = off(&cookbook(kind, f, gain, q, rate));
                        let what = format!("{rate} {kind:?} {f} Hz, {gain} dB, Q {q}: {ours:.2} dB off, cookbook {usual:.2}");
                        assert!(ours < usual.max(0.35) && ours < 1.45, "{what}");
                    }
                }
            }
        }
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

    /// Everything but the tone itself, against the tone, while bass bands move with music playing
    #[test]
    fn dragging_a_bass_band_leaves_nothing_but_the_bass() {
        let rate = 48000.0;
        for hertz in [40.0, 400.0] {
            let mut eq = Equalizer::<1>::new(&[band(Kind::Peak, 60.0, 0.0, 0.707); 3], rate);
            let mut x: Vec<[f32; 1]> = (0..48000).map(|i| [(TAU * hertz * i as f64 / rate).sin() as f32 * 0.25]).collect();
            for (n, block) in x.chunks_mut(480).enumerate() {
                if (10..60).contains(&n) {
                    let bands = [60.0, 150.0, 350.0].map(|f| band(Kind::Peak, f, (n as f64 - 10.0) / 8.0, 0.707));
                    eq.set(&bands);
                }
                eq.process(block);
            }
            // Eight poles of high pass well above the tone leave only what the changes added.
            let high = [Section::new(&band(Kind::HighPass, hertz * 20.0, 0.0, 0.7), rate).unwrap(); 4];
            let mut z = [[[0.0; 1]; 2]; 4];
            let mut worst = 0f64;
            for (i, v) in x.iter().enumerate() {
                let y = high.iter().zip(&mut z).fold([v[0] as f64], |y, (s, z)| s.run(z, y));
                if i > 2400 {
                    worst = worst.max(y[0].abs());
                }
            }
            let db = 20.0 * (worst / 0.25).log10();
            assert!(db < -78.0, "{hertz} Hz: {db} dB");
        }
    }

    #[test]
    fn a_band_that_was_off_comes_back_without_its_old_sound() {
        let on = [band(Kind::Peak, 60.0, 12.0, 0.707)];
        let mut eq = Equalizer::<1>::new(&on, 48000.0);
        let mut x: Vec<[f32; 1]> = (0..9600).map(|i| [(TAU * 60.0 * i as f64 / 48000.0).sin() as f32 * 0.5]).collect();
        eq.process(&mut x[..4830]);
        eq.set(&[]);
        eq.process(&mut x[4830..]);
        let mut silence = vec![[0.0]; 9600];
        eq.process(&mut silence);
        assert!(eq.at_rest());
        eq.set(&on);
        eq.process(&mut silence);
        let peak = silence.iter().fold(0f32, |m, v| m.max(v[0].abs()));
        assert_eq!(peak, 0.0, "a thump out of silence");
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
