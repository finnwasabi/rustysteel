//! Finds an equaliser for one voice on one microphone, from a few seconds of talking. The goal is the average spectrum of
//! speech, but only part of the way: a voice should stay that voice.
use crate::{
    changer::Tracker,
    db,
    eq::{Band, Equalizer, Kind, Section},
    polish::{lufs, Ear, TARGET},
};
use realfft::{num_complex::Complex32, RealFftPlanner};
use serde::{Deserialize, Serialize};
use std::{f64::consts::TAU, fmt};

const RATE: f64 = 48_000.0;
pub const BANDS: usize = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Peak {
    pub hz: f64,
    /// 0 when it is not needed
    pub db: f64,
    pub q: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Studio {
    pub bands: [Peak; BANDS],
    pub highpass: f64,
    /// dB. Comes first, so that everything after it gets a voice of the usual loudness.
    pub gain: f64,
}

impl Studio {
    /// The equaliser alone, without `gain`
    pub fn bands(&self) -> [Band; BANDS + 1] {
        let band = |kind, frequency, gain, q| Band {
            enabled: true,
            q,
            frequency,
            gain,
            kind,
        };
        std::array::from_fn(|i| match i {
            0 => band(Kind::HighPass, self.highpass, 0.0, 0.707),
            _ => band(Kind::Peak, self.bands[i - 1].hz, self.bands[i - 1].db, self.bands[i - 1].q),
        })
    }
}

/// Why a recording is of no use
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    /// Less than 3 seconds
    Short,
    Quiet,
    Clipped,
    /// Less than 1.5 seconds of it is a voice.
    Silent,
    /// The room is almost as loud as the voice.
    Noisy,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Short => "The recording is too short. Talk for at least 3 seconds.",
            Self::Quiet => "The voice is too quiet. Move closer to the microphone or turn it up in Windows.",
            Self::Clipped => "The microphone is too loud and distorts. Turn it down in Windows or move away from it.",
            Self::Silent => "There is not enough talking in the recording. Keep talking until it ends.",
            Self::Noisy => "The room is almost as loud as the voice. Turn off the noise or move closer to the microphone.",
        })
    }
}

impl std::error::Error for Problem {}

/// Third octaves from 100 Hz to 12.5 kHz
const THIRDS: usize = 22;
/// Average spectrum of speech in dB in each of them, 17 samples of 12 languages, Vietnamese among them: table II of
/// Byrne et al., "An international comparison of long-term average speech spectra" (1994). The bass is where the pitch is,
/// so men and women each get their own.
const MEN: [f64; THIRDS] = [
    54.4, 57.7, 56.8, 58.2, 59.7, 60.0, 62.4, 62.6, 60.6, 55.7, 53.1, 53.7, 52.3, 48.7, 48.9, 47.0, 46.0, 44.4, 43.3, 42.4, 41.9, 39.8,
];
const WOMEN: [f64; THIRDS] = [
    37.5, 40.1, 53.4, 62.2, 60.9, 58.1, 61.7, 61.7, 60.4, 58.0, 54.3, 52.3, 51.7, 48.8, 47.3, 46.7, 45.3, 44.6, 45.2, 44.9, 45.0, 42.8,
];
/// Hz of the pitch between the two
const BETWEEN: f64 = 155.0;

/// Difference in dB from the average that is normal between people
const USUAL: f64 = 2.5;

fn hertz(third: usize) -> f64 {
    1000.0 * 2f64.powf((third as f64 - 10.0) / 3.0)
}

const WINDOW: usize = 19_200;
const HOP: usize = 4800;
const SIZE: usize = 16_384;
/// Loudness in LUFS below which even the most gain is not enough
const QUIETEST: f64 = -50.0;
const MOST_GAIN: f64 = 24.0;

/// Loudness of each window, and its mean over those that count, after BS.1770 but with a gate 10 below for talking
fn loudness(x: &[f32]) -> (Vec<f64>, Option<f64>) {
    let mut ear = Ear::default();
    let power: Vec<f64> = x.iter().map(|x| ear.step(*x).powi(2)).collect();
    let mean = |x: &[f64]| x.iter().sum::<f64>() / x.len() as f64;
    let windows: Vec<f64> = power.windows(WINDOW).step_by(HOP).map(mean).collect();
    let above = |least: f64| {
        let kept: Vec<f64> = windows.iter().copied().filter(|w| lufs(*w) > least).collect();
        (!kept.is_empty()).then(|| lufs(mean(&kept)))
    };
    let level = above(-70.0).and_then(|l| above(l - 10.0));
    (windows.iter().map(|w| lufs(*w)).collect(), level)
}

/// Power in each third octave, the mean over some windows
fn thirds<'a>(windows: impl Iterator<Item = &'a [f32]>) -> [f64; THIRDS] {
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(SIZE);
    let mut time = fft.make_input_vec();
    let mut out: Vec<Complex32> = fft.make_output_vec();
    let mut power = vec![0.0; out.len()];
    let mut n = 0.0;
    for w in windows {
        for (i, (t, x)) in time.iter_mut().zip(&w[(WINDOW - SIZE) / 2..]).enumerate() {
            *t = x * (0.5 - 0.5 * (TAU * i as f64 / SIZE as f64).cos()) as f32;
        }
        fft.process(&mut time, &mut out).expect("sizes match");
        power.iter_mut().zip(&out).for_each(|(p, o)| *p += o.norm_sqr() as f64);
        n += 1.0;
    }
    std::array::from_fn(|i| {
        let edge = |side: f64| hertz(i) * 2f64.powf(side / 6.0) * SIZE as f64 / RATE;
        power[edge(-1.0).round() as usize..edge(1.0).round() as usize].iter().sum::<f64>() / f64::max(n, 1.0)
    })
}

/// Pitch in Hz for every 5 ms, where there is one
fn pitch(x: &[f32]) -> Vec<Option<f64>> {
    let mut t = Tracker::new();
    x.iter()
        .filter_map(|x| match t.push(*x, true) {
            true => Some(t.voiced.then(|| RATE / t.period)),
            false => None,
        })
        .collect()
}

/// More of `cut_off` than this in a recording is too much.
pub const CUT: usize = 5;

/// How often the wave stays at the top for some samples, as one does that is cut off. Only the sound of the microphone itself
/// shows that, because the limiter after it bends the tops.
pub fn cut_off(sound: &[f32]) -> usize {
    let flat = |w: &&[f32]| w.iter().all(|x| x.abs() > 0.985 && x.signum() == w[0].signum());
    sound.windows(3).filter(flat).count()
}

/// `sound` is one channel at 48 kHz, before any equaliser that will still run after this one is found.
pub fn analyse(sound: &[f32]) -> Result<Studio, Problem> {
    if sound.len() < 3 * RATE as usize {
        return Err(Problem::Short);
    }
    if sound.iter().any(|x| !x.is_finite()) {
        return Err(Problem::Clipped);
    }
    if cut_off(sound) > CUT {
        return Err(Problem::Clipped);
    }
    let (levels, level) = loudness(sound);
    let level = level.filter(|l| *l > QUIETEST).ok_or(Problem::Quiet)?;
    let window = |i: usize| &sound[i * HOP..][..WINDOW];
    let talk: Vec<usize> = (0..levels.len()).filter(|i| levels[*i] > level - 10.0).collect();
    let melody = pitch(sound);
    let mut tones: Vec<f64> = melody.iter().flatten().copied().collect();
    if talk.len() < 12 || tones.len() < 40 {
        return Err(Problem::Silent);
    }
    tones.sort_by(f64::total_cmp);
    // The lowest few may be mistakes.
    let (lowest, usual) = (tones[tones.len() / 20], tones[tones.len() / 2]);
    let voice = thirds(talk.iter().map(|i| window(*i)));

    // The quietest windows without a wave are the room, if there was a pause at all.
    let tones = |i: usize| melody[i * HOP / 240..][..WINDOW / 240].iter().flatten().count();
    let mut quiet: Vec<usize> = (0..levels.len()).filter(|i| tones(*i) * 10 < WINDOW / 240).collect();
    quiet.sort_by(|a, b| levels[*a].total_cmp(&levels[*b]));
    quiet.truncate(levels.len().div_ceil(20));
    let pause = !quiet.is_empty();
    let room = thirds(quiet.iter().map(|i| window(*i)));
    let above = |i: usize| 10.0 * ((voice[i] + 1e-12) / (room[i] + 1e-12)).log10();
    let hum = quiet.last().is_some_and(|i| levels[*i] > level - 10.0);
    if hum || pause && (3..17).map(above).sum::<f64>() / 14.0 < 8.0 {
        return Err(Problem::Noisy);
    }

    let wanted = if usual < BETWEEN { MEN } else { WOMEN };
    let highpass = (0.7 * lowest).clamp(60.0, 100.0);
    // Below the pitch there is no voice, only the room.
    let first = (0..THIRDS).find(|i| hertz(*i) > lowest * 0.95).unwrap_or(0);
    let off: Vec<f64> = (first..THIRDS).map(|i| 10.0 * (voice[i] + 1e-12).log10() - wanted[i]).collect();
    // Bands never fit exactly, so look at the result and correct it a few times.
    let mut goal: Vec<(f64, f64)> = (first..THIRDS).map(|i| (hertz(i), 0.0)).collect();
    let mut bands = fit(&goal);
    for _ in 0..4 {
        let now: Vec<f64> = off.iter().zip(&goal).map(|(o, (hz, _))| o + sum(&bands, *hz)).collect();
        let smooth: Vec<f64> = (0..now.len())
            .map(|i| {
                let near = &now[i.saturating_sub(1)..(i + 2).min(now.len())];
                near.iter().sum::<f64>() / near.len() as f64
            })
            .collect();
        let mean = smooth.iter().sum::<f64>() / smooth.len() as f64;
        for (i, (s, (hz, change))) in smooth.iter().zip(&mut goal).enumerate() {
            let off = s - mean;
            // About 0.6 of what is 6 dB off, and nothing of what is only this voice. Without the second part, looking at
            // the result again would find something again.
            *change = (*change + off.clamp(-USUAL, USUAL) - off).clamp(-6.0, 4.0);
            // More of a voice that is close to the noise would only be more noise. Without a pause nobody knows.
            if *hz > 6000.0 && (!pause || above(first + i) < 15.0) {
                *change = change.min(0.0);
            }
        }
        bands = fit(&goal);
    }
    let mut studio = Studio { bands, highpass, gain: 0.0 };
    let mut after: Vec<[f32; 1]> = sound.iter().map(|x| [*x]).collect();
    Equalizer::<1>::new(&studio.bands(), RATE).process(&mut after);
    let level = loudness(after.as_flattened()).1.unwrap_or(level);
    studio.gain = (TARGET - level).clamp(0.0, MOST_GAIN);
    Ok(studio)
}

fn curve(p: &Peak, at: f64) -> f64 {
    let band = Band {
        enabled: true,
        q: p.q,
        frequency: p.hz,
        gain: p.db,
        kind: Kind::Peak,
    };
    Section::new(&band, RATE).map_or(0.0, |s| s.response(at, RATE))
}

fn sum(bands: &[Peak; BANDS], at: f64) -> f64 {
    bands.iter().map(|b| curve(b, at)).sum()
}

/// Smallest change in dB worth a band
const WORTH: f64 = 0.75;

/// Bands whose sum comes close to `goal`, pairs of Hz and dB
fn fit(goal: &[(f64, f64)]) -> [Peak; BANDS] {
    let mut bands = [Peak { hz: 1000.0, db: 0.0, q: 1.0 }; BANDS];
    let miss = |bands: &[Peak; BANDS]| -> f64 {
        let error = |(hz, want): &(f64, f64)| {
            let e = sum(bands, *hz) - want;
            // Too much boost is worse than too little.
            e * e * if e > 0.0 && *hz > 6000.0 { 4.0 } else { 1.0 }
        };
        goal.iter().map(error).sum()
    };
    for n in 0..BANDS {
        let left = |(hz, want): &(f64, f64)| (*hz, want - sum(&bands, *hz));
        let (hz, db) = goal.iter().map(left).fold((0.0, 0f64), |m, x| if x.1.abs() > m.1.abs() { x } else { m });
        if db.abs() < WORTH {
            break;
        }
        bands[n] = Peak { hz, db, q: 1.4 };
        // Moves every value a little for as long as that helps.
        let mut best = miss(&bands);
        let mut step = 1.0;
        while step > 0.02 {
            let before = best;
            for i in 0..=n {
                for what in 0..6 {
                    let mut new = bands;
                    let b = &mut new[i];
                    let factor = 2f64.powf(0.5 * step * if what % 2 == 0 { 1.0 } else { -1.0 });
                    match what / 2 {
                        0 => b.hz = (b.hz * factor).clamp(goal[0].0, goal[goal.len() - 1].0),
                        1 => b.q = (b.q * factor).clamp(0.5, 2.0),
                        _ => b.db = (b.db + 2.0 * step * if what % 2 == 0 { 1.0 } else { -1.0 }).clamp(-6.0, 4.0),
                    }
                    let e = miss(&new);
                    if e < best {
                        (bands, best) = (new, e);
                    }
                }
            }
            if best > before * 0.999 {
                step /= 2.0;
            }
        }
    }
    for b in &mut bands {
        // Whole tenths are easier to read, and nobody hears the rest.
        *b = Peak {
            hz: b.hz.round(),
            db: (b.db * 10.0).round() / 10.0,
            q: (b.q * 100.0).round() / 100.0,
        };
    }
    bands.sort_by(|a, b| (a.db == 0.0).cmp(&(b.db == 0.0)).then(a.hz.total_cmp(&b.hz)));
    bands
}

/// Linear gain of `studio`, 1 without it
pub fn gain(studio: &Option<Studio>) -> f32 {
    studio.map_or(1.0, |s| {
        if s.gain.is_finite() {
            db(s.gain.clamp(0.0, MOST_GAIN)) as f32
        } else {
            1.0
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        changer::tests::{speech, Noise},
        eq::response,
    };

    fn coloured(x: &[f32], bands: &[Band]) -> Vec<f32> {
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        Equalizer::<1>::new(bands, RATE).process(&mut y);
        y.into_flattened()
    }

    fn band(kind: Kind, frequency: f64, gain: f64, q: f64) -> Band {
        Band {
            enabled: true,
            q,
            frequency,
            gain,
            kind,
        }
    }

    /// A made voice whose average spectrum is the one of speech, so that only what a microphone does to it is found
    fn voice(seconds: f64, pitch: f64, seed: u32) -> Vec<f32> {
        let x = speech(seconds, pitch, seed);
        let wanted = if pitch < BETWEEN { MEN } else { WOMEN };
        // Learned from another recording than those of the tests
        let learn = speech(20.0, pitch, 77);
        let all = thirds(learn.windows(WINDOW).step_by(HOP));
        let off: Vec<(f64, f64)> = (0..THIRDS)
            .filter(|i| hertz(*i) > pitch * 0.8)
            .map(|i| (hertz(i), wanted[i] - 10.0 * all[i].log10()))
            .collect();
        let mean = off.iter().map(|o| o.1).sum::<f64>() / off.len() as f64;
        // Third octave bands on top of each other, a few rounds until their sum fits
        let mut bands: Vec<Band> = off.iter().map(|(f, _)| band(Kind::Peak, *f, 0.0, 3.0)).collect();
        for _ in 0..30 {
            let now: Vec<f64> = off.iter().map(|(f, _)| response(&bands, *f, RATE)).collect();
            for ((b, o), now) in bands.iter_mut().zip(&off).zip(now) {
                b.gain = (b.gain + 0.4 * (o.1 - mean - now)).clamp(-30.0, 30.0);
            }
        }
        let mut y = x;
        for part in bands.chunks(BANDS + 1) {
            y = coloured(&y, part);
        }
        loud(&y, -26.0)
    }

    fn loud(x: &[f32], wanted: f64) -> Vec<f32> {
        let gain = db(wanted - loudness(x).1.expect("a voice")) as f32;
        x.iter().map(|x| x * gain).collect()
    }

    fn change(s: &Studio, hz: f64) -> f64 {
        response(&s.bands()[1..], hz, RATE)
    }

    #[test]
    fn a_good_voice_is_left_alone() {
        for hz in [115.0, 210.0] {
            let s = analyse(&voice(10.0, hz, 3)).unwrap();
            for i in 1..THIRDS - 1 {
                assert!(change(&s, hertz(i)).abs() < 2.0, "{hz}: {s:?}");
            }
            assert!((s.gain - 6.0).abs() < 1.0, "{s:?}");
            assert!((60.0..=100.0).contains(&s.highpass));
        }
    }

    #[test]
    fn a_bad_microphone_is_made_better() {
        for hz in [115.0, 210.0] {
            let good = voice(10.0, hz, 3);
            let plain = analyse(&good).unwrap();
            for (bad, at, sign) in [
                (band(Kind::Peak, 300.0, 9.0, 0.8), 300.0, -1.0),
                (band(Kind::Peak, 3000.0, -9.0, 0.8), 3000.0, 1.0),
                (band(Kind::HighShelf, 4000.0, 8.0, 0.7), 8000.0, -1.0),
            ] {
                let s = analyse(&loud(&coloured(&good, &[bad]), -26.0)).unwrap();
                let moved = (change(&s, at) - change(&plain, at)) * sign;
                assert!((1.5..7.0).contains(&moved), "{hz} Hz with {bad:?}: {moved} dB, {s:?}");
            }
        }
    }

    #[test]
    fn found_twice_it_is_the_same() {
        for hz in [115.0, 210.0] {
            let bad = [band(Kind::Peak, 300.0, 6.0, 0.8), band(Kind::Peak, 3000.0, -5.0, 0.8)];
            let once = |seed| analyse(&loud(&coloured(&voice(10.0, hz, seed), &bad), -30.0)).unwrap();
            let (a, b) = (once(3), once(8));
            let x = loud(&coloured(&voice(10.0, hz, 3), &bad), -30.0);
            let gain = db(a.gain) as f32;
            let better: Vec<f32> = coloured(&x, &a.bands()).iter().map(|x| x * gain).collect();
            let again = analyse(&better).unwrap();
            let mut worst = [0f64; 2];
            for i in 2..THIRDS - 1 {
                let off = change(&a, hertz(i)) - change(&b, hertz(i));
                // Two recordings are never the same, so this is about the voices as well.
                assert!(off.abs() < 2.5, "{hz} Hz at {:.0}: {off} dB apart", hertz(i));
                let more = change(&again, hertz(i));
                assert!(more.abs() < 1.0, "{hz} Hz at {:.0}: {more} dB more", hertz(i));
                worst = [worst[0].max(off.abs()), worst[1].max(more.abs())];
            }
            println!("{hz} Hz: {worst:.2?} dB at most, {a:?}, then {again:?}");
            assert!(again.gain < 1.0);
        }
    }

    #[test]
    fn says_what_is_wrong() {
        let good = speech(6.0, 120.0, 3);
        assert_eq!(analyse(&good[..100_000]), Err(Problem::Short));
        assert_eq!(analyse(&vec![0.0; 300_000]), Err(Problem::Quiet));
        assert_eq!(analyse(&loud(&good, -60.0)), Err(Problem::Quiet));
        let clipped: Vec<f32> = good.iter().map(|x| (x * 4.0).clamp(-1.0, 1.0)).collect();
        assert_eq!(analyse(&clipped), Err(Problem::Clipped));
        let mut noise = Noise(2);
        let hiss: Vec<f32> = (0..300_000).map(|_| (noise.next() * 0.1) as f32).collect();
        assert_eq!(analyse(&hiss), Err(Problem::Silent));
        let word: Vec<f32> = good.iter().enumerate().map(|(i, x)| if i < 30_000 { *x } else { x * 0.001 }).collect();
        assert_eq!(analyse(&word), Err(Problem::Silent));
        let fan: Vec<f32> = good.iter().map(|x| x + (noise.next() * 0.12) as f32).collect();
        assert_eq!(analyse(&fan), Err(Problem::Noisy));
        assert!(analyse(&[f32::NAN; 200_000]).is_err());
    }

    #[test]
    fn hiss_is_not_turned_up() {
        let mut noise = Noise(2);
        let dull = coloured(&voice(10.0, 120.0, 3), &[band(Kind::HighShelf, 5000.0, -20.0, 0.7)]);
        let x: Vec<f32> = loud(&dull, -26.0).iter().map(|x| x + (noise.next() * 0.003) as f32).collect();
        let s = analyse(&x).unwrap();
        for hz in [7000.0, 9000.0, 12_000.0] {
            assert!(change(&s, hz) < 1.0, "{} dB at {hz}: {s:?}", change(&s, hz));
        }
    }
}
