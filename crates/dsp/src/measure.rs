//! Numbers by which the spatial sound is judged, from its impulse responses alone. For tests and the `surround` example.
use realfft::{num_complex::Complex64, RealFftPlanner};

const RATE: f64 = 48_000.0;
const SIZE: usize = 1 << 14;
type Spectrum = Vec<Complex64>;

pub fn spectrum(h: &[f64]) -> Spectrum {
    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(SIZE);
    let mut t = vec![0.0; SIZE];
    t[..h.len()].copy_from_slice(h);
    let mut f = fft.make_output_vec();
    fft.process(&mut t, &mut f).expect("sizes match");
    f
}

/// Twelve frequencies in each octave from 100 Hz to 16 kHz
pub fn frequencies() -> impl Iterator<Item = f64> {
    (0..88).map(|i| 100.0 * 2f64.powf(i as f64 / 12.0))
}

/// Power in dB around each of `frequencies`, a third of an octave wide
pub fn smooth(power: impl Fn(usize) -> f64) -> Vec<f64> {
    let bin = |f: f64| f * SIZE as f64 / RATE;
    frequencies()
        .map(|f| {
            let (lo, hi) = (
                bin(f * 2f64.powf(-1.0 / 6.0)).round() as usize,
                bin(f * 2f64.powf(1.0 / 6.0)).round() as usize,
            );
            10.0 * ((lo..=hi).map(&power).sum::<f64>() / (hi - lo + 1) as f64).log10()
        })
        .collect()
}

/// Level in dB for each of `frequencies`, against plain stereo.
pub struct Colour {
    /// The same sound on both front speakers, for each ear: voices, bass and drums in music
    pub middle: [Vec<f64>; 2],
    /// Unrelated sound on both front speakers, for each ear
    pub wide: [Vec<f64>; 2],
    /// The centre speaker, for each ear
    pub centre: [Vec<f64>; 2],
    /// Unrelated sound on all speakers but the LFE, both ears together
    pub around: Vec<f64>,
}

/// Channels in the order of `surround`, two ears each
pub fn colour(h: &[[Vec<f64>; 2]]) -> Colour {
    let f: Vec<[Spectrum; 2]> = h.iter().map(|c| [spectrum(&c[0]), spectrum(&c[1])]).collect();
    Colour {
        middle: [0, 1].map(|e| smooth(|b| (f[0][e][b] + f[1][e][b]).norm_sqr())),
        wide: [0, 1].map(|e| smooth(|b| f[0][e][b].norm_sqr() + f[1][e][b].norm_sqr())),
        centre: [0, 1].map(|e| smooth(|b| 2.0 * f[2][e][b].norm_sqr())),
        around: smooth(|b| [0, 1, 2, 4, 5, 6, 7].iter().flat_map(|c| &f[*c]).map(|f| f[b].norm_sqr()).sum::<f64>() / 7.0),
    }
}

/// Lowest and highest
pub fn range(x: &[f64]) -> (f64, f64) {
    x.iter().fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)))
}

/// Loudness in dB of pink noise, with the K weighting of broadcast loudness (ITU-R BS.1770), against the same noise at 0 dB
pub fn loudness(level: &[f64]) -> f64 {
    let bands = [crate::eq::Kind::HighPass, crate::eq::Kind::HighShelf].map(|kind| crate::eq::Band {
        enabled: true,
        q: if kind == crate::eq::Kind::HighPass {
            0.5
        } else {
            std::f64::consts::FRAC_1_SQRT_2
        },
        frequency: if kind == crate::eq::Kind::HighPass { 38.0 } else { 1500.0 },
        gain: 4.0,
        kind,
    });
    let (mut sum, mut all) = (0.0, 0.0);
    // Pink noise has the same power in every step of an octave.
    for (f, l) in frequencies().zip(level) {
        let w = 10f64.powf(crate::eq::response(&bands, f, RATE) / 10.0);
        sum += w * 10f64.powf(l / 10.0);
        all += w;
    }
    10.0 * (sum / all).log10()
}

/// How much later the right ear hears it, in microseconds, between 300 and 1500 Hz, where the ear judges sides by time
pub fn delay(h: &[Vec<f64>; 2]) -> f64 {
    let f = [spectrum(&h[0]), spectrum(&h[1])];
    let bin = |hz: f64| (hz * SIZE as f64 / RATE) as usize;
    let at = |t: f64| -> f64 {
        (bin(300.0)..bin(1500.0))
            .map(|b| (f[0][b] * f[1][b].conj() * Complex64::from_polar(1.0, -std::f64::consts::TAU * b as f64 * t / SIZE as f64)).re)
            .sum()
    };
    let best = (-500..=500).map(|i| i as f64 / 10.0).max_by(|a, b| at(*a).total_cmp(&at(*b)));
    best.unwrap_or_default() / RATE * 1e6
}

/// Left ear against right ear in dB, for each of `frequencies`
pub fn sides(h: &[Vec<f64>; 2]) -> Vec<f64> {
    let [l, r] = [0, 1].map(|e| {
        let f = spectrum(&h[e]);
        smooth(|b| f[b].norm_sqr())
    });
    l.iter().zip(&r).map(|(l, r)| l - r).collect()
}

/// Seconds until the sound has fallen by 60 dB, from the slope between -5 and -25 dB of what is left after `from` samples
pub fn decay(h: &[f64], from: usize) -> f64 {
    let mut left: Vec<f64> = h[from..]
        .iter()
        .rev()
        .scan(0.0, |s, x| {
            *s += x * x;
            Some(*s)
        })
        .collect();
    left.reverse();
    let when = |db: f64| left.iter().position(|e| 10.0 * (e / left[0]).log10() < db).unwrap_or(left.len()) as f64;
    (when(-25.0) - when(-5.0)) / RATE * 3.0
}
