//! Virtual surround for two real speakers in front of the listener.
//!
//! Each ear hears both speakers, so sound meant for one ear has to be cancelled at the other. Where that works, both ears
//! get what a sound from the wanted direction would give them. It cannot work in the bass, where both ears hear nearly
//! the same, nor in the highest treble, where a centimetre is a whole wave. There the sound falls back to plain stereo.
//! Front speakers that stay where the real ones are come out untouched.
//!
//! Filters made for one head work on that head only. These are the best compromise over all measured heads, which also
//! makes them give up by themselves wherever heads differ too much.
use crate::{
    db,
    head::{names, Head, TAPS},
    surround::{add_delayed, energy, low_pass, room, Settings, LENGTH, LFE, RATE, ROOM_LEVEL},
};
use realfft::{num_complex::Complex64, RealFftPlanner};

/// Where the real speakers are: as far from each other as from the listener.
pub const ANGLE: f64 = 30.0;
/// Room for what the filters do ahead of the sound, 0.8 ms.
const START: usize = 40;
/// The listener's own room is already there, so ours is quieter than on headphones.
const LESS_ROOM: f64 = -6.0;
/// The chosen head counts as much as this many others.
const OWN: f64 = 5.0;
const LONG: usize = LENGTH * 2;
/// Cancelling works between these, in Hz.
const LOW: f64 = 220.0;
const HIGH: f64 = 8000.0;

type Pair = [Complex64; 2];

/// How far a solution may stray from plain stereo: near 0 it may do what it takes, from 1 on hardly anything.
fn caution(hertz: f64) -> f64 {
    0.01 + (LOW / hertz.max(1.0)).powi(4) + (hertz / HIGH).powi(6)
}

/// Sums over all heads for one frequency: what the speakers do to the ears, and what is missing there.
#[derive(Default, Clone, Copy)]
struct Sums {
    left: f64,
    right: f64,
    cross: Complex64,
    missing: Pair,
}

impl Sums {
    /// `c[ear][speaker]`
    fn add(&mut self, c: &[Pair; 2], missing: &Pair, weight: f64) {
        for (c, m) in c.iter().zip(missing) {
            self.left += c[0].norm_sqr() * weight;
            self.right += c[1].norm_sqr() * weight;
            self.cross += c[0].conj() * c[1] * weight;
            self.missing[0] += c[0].conj() * m * weight;
            self.missing[1] += c[1].conj() * m * weight;
        }
    }

    /// What to send to the speakers on top of plain stereo.
    fn solve(&self, caution: f64) -> Pair {
        let beta = caution * (self.left + self.right) / 2.0;
        let (a, d, y) = (self.left + beta, self.right + beta, self.missing);
        let det = a * d - self.cross.norm_sqr();
        [(y[0] * d - self.cross * y[1]) / det, (y[1] * a - self.cross.conj() * y[0]) / det]
    }
}

/// Plain stereo for a sound from `angle`: panned between the speakers in front, on one side from the speaker on.
fn pan(angle: f64) -> [f64; 2] {
    let a = angle.to_radians();
    let left = (a.sin() / ANGLE.to_radians().sin()).clamp(-1.0, 1.0);
    let k = (left + 1.0) * std::f64::consts::FRAC_PI_4;
    [k.sin(), k.cos()]
}

/// Impulse response from every channel to both speakers.
pub fn responses(s: &Settings) -> Option<Vec<[Vec<f64>; 2]>> {
    let own = Head::load(&s.head)?;
    let heads: Vec<(Head, f64)> = names()
        .iter()
        .filter_map(|n| Some((Head::load(n)?, if *n == s.head { OWN } else { 1.0 })))
        .collect();
    let mut plan = RealFftPlanner::<f64>::new();
    let (to, from) = (plan.plan_fft_forward(LONG), plan.plan_fft_inverse(LONG));
    let spectrum = |h: &[f64]| {
        let mut t = vec![0.0; LONG];
        t[..h.len()].copy_from_slice(h);
        let mut f = to.make_output_vec();
        to.process(&mut t, &mut f).expect("sizes match");
        f
    };
    let direct = |head: &Head, angle: f64| {
        head.paths(angle).map(|p| {
            let mut h = vec![0.0; TAPS + 128];
            add_delayed(&mut h, &p.filter, 16.0 + p.delay, 1.0);
            spectrum(&h)
        })
    };
    let real: Vec<_> = heads.iter().map(|(h, _)| [ANGLE, -ANGLE].map(|a| direct(h, a))).collect();
    let mut all = vec![];
    for (c, angle) in s.angles.iter().enumerate() {
        let gain = db(s.gains[c]);
        if c == LFE {
            let mut h = vec![0.0; LENGTH];
            add_delayed(&mut h, &low_pass(), START as f64, gain * std::f64::consts::FRAC_1_SQRT_2);
            all.push([h.clone(), h]);
            continue;
        }
        let plain = pan(*angle);
        let mut sums = vec![Sums::default(); LONG / 2 + 1];
        for ((head, weight), real) in heads.iter().zip(&real) {
            let wanted = direct(head, *angle);
            for (b, sum) in sums.iter_mut().enumerate() {
                let ears: [Pair; 2] = std::array::from_fn(|e| [real[0][e][b], real[1][e][b]]);
                let missing = std::array::from_fn(|e| wanted[e][b] - ears[e][0] * plain[0] - ears[e][1] * plain[1]);
                sum.add(&ears, &missing, *weight);
            }
        }
        // The room comes on top as it is. It has no direction to get right, and it does not come closer with the speaker.
        let around = s.room.map(|level| {
            let mut r = room(&own, *angle, START as f64, c as u64);
            let scale = db(ROOM_LEVEL + LESS_ROOM + level) * (1.0 / energy(&r)).sqrt();
            r.iter_mut().flatten().for_each(|x| *x *= scale);
            r
        });
        let mut out = [to.make_output_vec(), to.make_output_vec()];
        for (b, sum) in sums.iter().enumerate() {
            let more = sum.solve(caution(b as f64 * RATE / LONG as f64));
            let late = Complex64::from_polar(gain, -std::f64::consts::TAU * (b * START) as f64 / LONG as f64);
            for i in 0..2 {
                out[i][b] = (more[i] + plain[i]) * late;
            }
        }
        let mut out = out.map(|mut f| {
            f[0].im = 0.0;
            f[LONG / 2].im = 0.0;
            let mut t = vec![0.0; LONG];
            from.process(&mut f, &mut t).expect("sizes match");
            t.truncate(LENGTH);
            t.iter_mut().for_each(|x| *x /= LONG as f64);
            t
        });
        for (o, r) in out.iter_mut().flatten().zip(around.iter().flatten().flatten()) {
            *o += r;
        }
        all.push(out);
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            speakers: true,
            room: None,
            ..Settings::default()
        }
    }

    /// What reaches the ears of the head called `name`, sitting between two real speakers that get `h`, or with `None`
    /// hearing a real sound from `angle`.
    fn ears(name: &str, h: Option<&[Vec<f64>; 2]>, angle: f64) -> [Vec<Complex64>; 2] {
        let head = Head::load(name).unwrap();
        let mut plan = RealFftPlanner::<f64>::new();
        let to = plan.plan_fft_forward(LONG);
        let spectrum = |h: &[f64]| {
            let mut t = vec![0.0; LONG];
            t[..h.len()].copy_from_slice(h);
            let mut f = to.make_output_vec();
            to.process(&mut t, &mut f).unwrap();
            f
        };
        let path = |a: f64| {
            head.paths(a).map(|p| {
                let mut h = vec![0.0; TAPS + 128];
                add_delayed(&mut h, &p.filter, 16.0 + p.delay, 1.0);
                spectrum(&h)
            })
        };
        let Some(h) = h else { return path(angle) };
        let (l, r, x) = (path(ANGLE), path(-ANGLE), [spectrum(&h[0]), spectrum(&h[1])]);
        std::array::from_fn(|e| (0..=LONG / 2).map(|b| l[e][b] * x[0][b] + r[e][b] * x[1][b]).collect())
    }

    /// How much later the right ear hears it, in microseconds, between 300 and 1500 Hz, where the ear judges sides by time.
    fn delay(e: &[Vec<Complex64>; 2]) -> f64 {
        let bin = |hz: f64| (hz * LONG as f64 / RATE) as usize;
        let at = |t: f64| -> f64 {
            (bin(300.0)..bin(1500.0))
                .map(|b| (e[0][b] * e[1][b].conj() * Complex64::from_polar(1.0, -std::f64::consts::TAU * b as f64 * t / LONG as f64)).re)
                .sum()
        };
        let best = (-500..=500).map(|i| i as f64 / 10.0).max_by(|a, b| at(*a).total_cmp(&at(*b))).unwrap();
        best / RATE * 1e6
    }

    /// Error against `real` in dB, 200 Hz to 6 kHz: 0 is as wrong as silence.
    fn error(e: &[Vec<Complex64>; 2], real: &[Vec<Complex64>; 2]) -> f64 {
        let bin = |hz: f64| (hz * LONG as f64 / RATE) as usize;
        let late = |b: usize| Complex64::from_polar(1.0, std::f64::consts::TAU * (b * START) as f64 / LONG as f64);
        let (mut wrong, mut all) = (0.0, 0.0);
        for (e, r) in e.iter().zip(real) {
            for b in bin(200.0)..bin(6000.0) {
                wrong += (e[b] * late(b) - r[b]).norm_sqr() / b as f64;
                all += r[b].norm_sqr() / b as f64;
            }
        }
        10.0 * (wrong / all).log10()
    }

    #[test]
    fn stereo_passes_untouched() {
        let h = responses(&settings()).unwrap();
        for (c, own) in [(0, 0), (1, 1)] {
            for (s, h) in h[c].iter().enumerate() {
                for (i, x) in h.iter().enumerate() {
                    let want = if s == own && i == START { 1.0 } else { 0.0 };
                    assert!((x - want).abs() < 1e-6, "channel {c}, speaker {s}, sample {i}: {x}");
                }
            }
        }
    }

    #[test]
    fn sides_and_back_arrive_like_real_sounds_on_every_head() {
        let mut stereo = [vec![0.0; LENGTH], vec![0.0; LENGTH]];
        stereo[0][START] = 1.0;
        // Made for another head than the one that listens
        let [d1, h20] = ["D1", "H20"].map(|head| {
            responses(&Settings {
                head: head.into(),
                ..settings()
            })
            .unwrap()
        });
        for (c, angle) in [(6, 90.0), (4, 150.0)] {
            let mut sum = [0f64; 4];
            for name in names() {
                let h = if name == "D1" { &h20 } else { &d1 };
                let real = ears(&name, None, angle);
                let (ours, plain) = (ears(&name, Some(&h[c]), angle), ears(&name, Some(&stereo), angle));
                let one = [
                    (delay(&ours) - delay(&real)).abs(),
                    (delay(&plain) - delay(&real)).abs(),
                    error(&ours, &real),
                    error(&plain, &real),
                ];
                sum.iter_mut().zip(one).for_each(|(s, o)| *s += o / 20.0);
            }
            println!(
                "{angle}: ears {:.0} us off, plain stereo {:.0} us; error {:.1} dB, plain stereo {:.1} dB",
                sum[0], sum[1], sum[2], sum[3]
            );
            // Speakers at 30 degrees and a sound at 150 have the same delay by themselves, and differ in colour only.
            let sides = if angle == 90.0 { sum[0] < 80.0 && sum[1] > 400.0 } else { sum[0] < 30.0 };
            assert!(sides && sum[2] < sum[3] - 5.0, "{angle}: {sum:?}");
        }
    }

    #[test]
    fn nothing_gets_dangerously_loud_or_comes_before_its_time() {
        let mut s = settings();
        s.room = Some(0.0);
        for name in names() {
            s.head = name.clone();
            let mut most = 0f64;
            for h in responses(&s).unwrap().iter().flatten() {
                let mut plan = RealFftPlanner::<f64>::new();
                let to = plan.plan_fft_forward(LENGTH);
                let mut f = to.make_output_vec();
                to.process(&mut h.clone(), &mut f).unwrap();
                most = f.iter().map(|x| x.norm()).fold(most, f64::max);
                let end = h[LENGTH - 200..].iter().map(|x| x * x).sum::<f64>();
                assert!(end < 1e-4 * h.iter().map(|x| x * x).sum::<f64>().max(1e-3), "{name} wraps around");
            }
            assert!(20.0 * most.log10() < 4.0, "{name}: {} dB", 20.0 * most.log10());
        }
    }
}
