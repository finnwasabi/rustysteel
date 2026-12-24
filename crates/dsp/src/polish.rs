//! Finishing touches for the microphone: softer "s", no thumps from "p" and "b", an even level, and peaks that bend
//! instead of break. None of them looks ahead, so none makes the sound later.
use crate::{db, eq::Section};

const RATE: f64 = 48_000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    /// Turns sharp "s" sounds down
    pub sharp: bool,
    /// Turns the thump of breath on the microphone down
    pub plosive: bool,
    /// Slowly brings the voice to one loudness
    pub level: bool,
}

impl Settings {
    pub const OFF: Self = Self {
        sharp: false,
        plosive: false,
        level: false,
    };
}

/// Part of the way to a goal per sample, for a time constant in seconds
const fn speed(seconds: f64) -> f32 {
    (1.0 / (seconds * RATE)) as f32
}

fn decibel(power: f32) -> f32 {
    10.0 * (power + 1e-12).log10()
}

/// Follows a level up and down at different speeds.
fn follow(level: &mut f32, x: f32, up: f32, down: f32) {
    *level += (x - *level) * if x > *level { up } else { down };
    if *level < 1e-20 {
        *level = 0.0;
    }
}

/// Samples between two decisions
const STEP: usize = 16;

/// De-esser and plosive tamer
#[derive(Default)]
pub struct Tamer {
    band: [[f64; 1]; 2],
    /// Power of the "s" band, of everything, and of the bass
    sharp: f32,
    full: f32,
    /// One pole at 120 Hz, twice: the sound, and its power
    bass: f32,
    thump: f32,
    whole: f32,
    /// Power of the bass over the last 10 ms, one value per millisecond
    before: [f32; 10],
    at: usize,
    /// What is taken away, in dB, and as the share of the band that goes
    less: [f32; 2],
    goal: [f32; 2],
    share: [f32; 2],
    count: usize,
    /// Milliseconds until the levels above can be trusted, and until a thump is over
    wait: usize,
    hold: usize,
}

/// Longest thump in milliseconds. What stays longer is a deep voice.
const THUMP: usize = 60;

/// Band pass from 5 to 9 kHz, Q 0.8, with 0 dB in the middle
fn band() -> Section {
    static BAND: std::sync::OnceLock<Section> = std::sync::OnceLock::new();
    *BAND.get_or_init(|| {
        let w = std::f64::consts::TAU * 6708.0 / RATE;
        let alpha = w.sin() / 1.6;
        let a0 = 1.0 + alpha;
        Section::raw([alpha / a0, 0.0, -alpha / a0], [-2.0 * w.cos() / a0, (1.0 - alpha) / a0])
    })
}

impl Tamer {
    pub fn new() -> Self {
        band(); // here and not on the audio thread
        Self::default()
    }

    /// True when sound passes unchanged.
    pub fn idle(&self, s: Settings) -> bool {
        !s.sharp && !s.plosive && self.share == [0.0; 2]
    }

    pub fn process(&mut self, sound: &mut [[f32; 1]], s: Settings) {
        if self.idle(s) {
            self.wait = 20;
            return;
        }
        let section = band();
        for [x] in sound {
            let sharp = section.run(&mut self.band, [*x as f64])[0] as f32;
            self.bass += (*x - self.bass) * 0.0157; // one pole at 120 Hz
            follow(&mut self.sharp, sharp * sharp, speed(0.001), speed(0.04));
            // As fast up as the band, or the first moment of every word would count as sharp
            follow(&mut self.full, *x * *x, speed(0.001), speed(0.05));
            follow(&mut self.thump, self.bass * self.bass, speed(0.001), speed(0.02));
            follow(&mut self.whole, *x * *x, speed(0.001), speed(0.02));
            if self.count.is_multiple_of(STEP) {
                self.decide(s);
            }
            self.count = (self.count + 1) % 48;
            for (share, less) in self.share.iter_mut().zip(self.less) {
                // `less` moves in steps, this follows them smoothly.
                *share += (less - *share) * 0.05;
                if less == 0.0 && *share < 1e-5 {
                    *share = 0.0;
                }
            }
            *x -= self.share[0] * sharp + self.share[1] * self.bass;
        }
        for z in &mut self.band {
            if z[0].abs() < 1e-30 {
                z[0] = 0.0;
            }
        }
        if self.bass.abs() < 1e-20 {
            self.bass = 0.0;
        }
    }

    fn decide(&mut self, s: Settings) {
        let over = decibel(self.sharp) - decibel(self.full) + 8.0;
        let sharp = if s.sharp && self.full > 1e-6 {
            (0.7 * over).clamp(0.0, 8.0)
        } else {
            0.0
        };
        let thump = decibel(self.thump);
        if self.count == 0 {
            self.before[self.at] = self.thump;
            self.at = (self.at + 1) % self.before.len();
            self.wait = self.wait.saturating_sub(1);
            self.hold = self.hold.saturating_sub(1);
        }
        let rose = thump - decibel(self.before[self.at]);
        let deep = thump > decibel(self.whole) - 3.0;
        if s.plosive && deep && thump > -50.0 && rose > 12.0 && self.wait == 0 {
            self.goal[1] = self.goal[1].max((rose - 6.0).min(15.0));
            self.hold = THUMP;
        } else if !s.plosive || !deep || self.hold == 0 {
            self.goal[1] = 0.0;
        }
        self.goal[0] = sharp;
        const PART: f32 = STEP as f32;
        // The "s" band has its time in how its power is followed, the bass goes down in 2 ms and back in 80 ms.
        let speeds = [[0.3, 0.3], [PART * speed(0.002), PART * speed(0.08)]];
        for i in 0..2 {
            let now = decibel((1.0 - self.less[i]).powi(2)).min(0.0);
            let by = speeds[i][(-self.goal[i] > now) as usize];
            let next = now + (-self.goal[i] - now) * by;
            self.less[i] = if next > -0.01 && self.goal[i] == 0.0 {
                0.0
            } else {
                1.0 - db(next as f64) as f32
            };
        }
    }
}

/// Filter for loudness as the ear hears it: K weighting at 48 kHz from ITU-R BS.1770
#[derive(Default, Clone)]
pub(crate) struct Ear([[[f64; 1]; 2]; 2]);

impl Ear {
    pub fn step(&mut self, x: f32) -> f64 {
        const HEAD: Section = Section::raw(
            [1.53512485958697, -2.69169618940638, 1.19839281085285],
            [-1.69065929318241, 0.73248077421585],
        );
        const LOW: Section = Section::raw([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
        let y = HEAD.run(&mut self.0[0], [x as f64]);
        LOW.run(&mut self.0[1], y)[0]
    }

    fn settle(&mut self) {
        for z in self.0.iter_mut().flatten().flatten() {
            if z.abs() < 1e-30 {
                *z = 0.0;
            }
        }
    }
}

/// Mean square after `Ear`, in LUFS
pub(crate) fn lufs(power: f64) -> f64 {
    10.0 * (power + 1e-12).log10() - 0.691
}

/// Loudness the voice is brought to, in LUFS
pub const TARGET: f64 = -20.0;
/// Samples in a piece whose loudness counts as one, 100 ms
const PIECE: usize = 4800;
/// Pieces with a voice that the loudness is taken from, 3 s
const PIECES: usize = 30;
/// Pieces before it dares to change anything
const LEAST: usize = 5;
/// Pieces in which the quietest one is taken for the room, 4 s
const ROOM: usize = 40;
const MOST: f64 = 12.0;

/// Slow leveller. What it learned of the voice stays while nobody talks.
pub struct Leveller {
    ear: Ear,
    sum: f64,
    count: usize,
    pieces: [f64; PIECES],
    at: usize,
    full: usize,
    room: [f64; ROOM],
    talks: bool,
    /// dB
    gain: f64,
    goal: f64,
    /// Linear, and its change per sample
    now: f64,
    slope: f64,
}

impl Default for Leveller {
    fn default() -> Self {
        Self {
            ear: Ear::default(),
            sum: 0.0,
            count: 0,
            pieces: [0.0; PIECES],
            at: 0,
            full: 0,
            room: [f64::MAX; ROOM],
            talks: false,
            gain: 0.0,
            goal: 0.0,
            now: 1.0,
            slope: 0.0,
        }
    }
}

impl Leveller {
    /// True when sound passes unchanged.
    pub fn idle(&self, on: bool) -> bool {
        !on && self.gain == 0.0 && self.now == 1.0
    }

    pub fn process(&mut self, sound: &mut [[f32; 1]], on: bool) {
        if self.idle(on) {
            return;
        }
        for [x] in sound {
            self.sum += self.ear.step(*x).powi(2);
            *x = (*x as f64 * self.now) as f32;
            self.now += self.slope;
            self.count += 1;
            if self.count.is_multiple_of(STEP * 4) {
                self.step(on);
            }
            if self.count == PIECE {
                self.listen();
                self.count = 0;
                self.sum = 0.0;
            }
        }
        self.ear.settle();
    }

    fn step(&mut self, on: bool) {
        const SECONDS: f64 = (STEP * 4) as f64 / RATE;
        let change = if !on {
            (-self.gain).clamp(-24.0, 24.0) * 1f64.min(SECONDS * 24.0 / self.gain.abs().max(1e-9))
        } else if self.talks {
            (self.goal - self.gain).clamp(-3.0 * SECONDS, 1.0 * SECONDS)
        } else {
            0.0
        };
        self.gain += change;
        let goal = db(self.gain);
        self.slope = (goal - self.now) / (STEP * 4) as f64;
        if (goal - self.now).abs() < 1e-9 {
            (self.now, self.slope) = (goal, 0.0);
        }
        if !on && self.idle(on) {
            *self = Self::default();
        }
    }

    fn listen(&mut self) {
        let piece = self.sum / PIECE as f64;
        self.room.rotate_left(1);
        self.room[ROOM - 1] = piece;
        let quiet = lufs(self.room.iter().fold(f64::MAX, |a, b| a.min(*b)));
        let level = lufs(piece);
        // A voice comes and goes, a fan does not. Only what is loud anyway counts without a pause.
        self.talks = level > -55.0 && level > (quiet + 8.0).min(-38.0);
        if !self.talks {
            return;
        }
        self.pieces[self.at] = piece;
        self.at = (self.at + 1) % PIECES;
        self.full = (self.full + 1).min(PIECES);
        if self.full < LEAST {
            return;
        }
        // The ends of words are quieter than the voice. As in BS.1770, what is 10 dB below the mean does not count.
        let all = &self.pieces[..self.full];
        let mean = all.iter().sum::<f64>() / self.full as f64;
        let (sum, n) = all.iter().filter(|p| **p > mean * 0.1).fold((0.0, 0.0), |(s, n), p| (s + p, n + 1.0));
        self.goal = (TARGET - lufs(sum / n)).clamp(-MOST, MOST);
    }
}

/// Up to here nothing changes.
pub(crate) const KNEE: f32 = 0.7;

/// Bends peaks above `KNEE` so that they come close to 0.98 and never past it.
pub(crate) fn soften(x: f32) -> f32 {
    let top = x.abs();
    if top <= KNEE {
        return x;
    }
    (KNEE + 0.28 * ((top - KNEE) / 0.28).tanh()).min(0.98).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changer::tests::{largest, power, speech, vowel, Noise, A};
    use std::f64::consts::TAU;

    const SHARP: Settings = Settings {
        sharp: true,
        ..Settings::OFF
    };
    const PLOSIVE: Settings = Settings {
        plosive: true,
        ..Settings::OFF
    };

    fn tame(x: &[f32], s: Settings) -> Vec<f32> {
        let mut t = Tamer::new();
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        y.chunks_mut(480).for_each(|y| t.process(y, s));
        y.into_flattened()
    }

    fn level(x: &[f32]) -> Vec<f32> {
        let mut l = Leveller::default();
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        y.chunks_mut(480).for_each(|y| l.process(y, true));
        y.into_flattened()
    }

    /// Loudness in LUFS of the parts with a voice
    fn loudness(x: &[f32]) -> f64 {
        let mut e = Ear::default();
        let p: Vec<f64> = x.iter().map(|x| e.step(*x).powi(2)).collect();
        let w: Vec<f64> = p.chunks(19_200).map(|p| p.iter().sum::<f64>() / p.len() as f64).collect();
        let most = w.iter().fold(0.0, |a: f64, b| a.max(*b));
        let (sum, n) = w.iter().filter(|w| **w > most * 0.1).fold((0.0, 0.0), |(s, n), w| (s + w, n + 1.0));
        lufs(sum / n)
    }

    fn at(x: &[f32], wanted: f64) -> Vec<f32> {
        let gain = db(wanted - loudness(x)) as f32;
        x.iter().map(|x| x * gain).collect()
    }

    #[test]
    fn loudness_is_the_one_of_the_standard() {
        // BS.1770: a full tone of 997 Hz on one channel is -3.01 LUFS.
        let mut e = Ear::default();
        let p: Vec<f64> = (0..96_000)
            .map(|i| e.step((TAU * 997.0 * i as f64 / RATE).sin() as f32).powi(2))
            .collect();
        assert!((lufs(p[48_000..].iter().sum::<f64>() / 48_000.0) + 3.01).abs() < 0.01);
    }

    #[test]
    fn off_changes_nothing() {
        let x = speech(1.0, 120.0, 1);
        assert_eq!(tame(&x, Settings::OFF), x);
        let mut l = Leveller::default();
        let mut y = [[0.5]; 480];
        l.process(&mut y, false);
        assert_eq!(y, [[0.5]; 480]);
    }

    #[test]
    fn sharp_sounds_go_down_and_vowels_stay() {
        for hertz in [100.0, 180.0, 240.0] {
            let x = vowel(48_000, A, |_| hertz);
            let y = tame(&x, SHARP);
            // From the first moment on
            for n in [0..4800, 24_000..48_000] {
                let off = power(&y[n.clone()]) - power(&x[n]);
                assert!(off.abs() < 0.5, "{off} dB at {hertz} Hz");
            }
        }
        for loud in [0.05, 0.5] {
            let x: Vec<f32> = (0..48_000)
                .map(|i| {
                    if i % 9600 < 4800 {
                        (loud * (TAU * 7000.0 * i as f64 / RATE).sin()) as f32
                    } else {
                        0.0
                    }
                })
                .collect();
            let y = tame(&x, SHARP);
            let off = power(&y[9600 + 480..9600 + 4800]) - power(&x[9600 + 480..9600 + 4800]);
            assert!((-8.0..-4.0).contains(&off), "{off} dB");
        }
    }

    /// Breath on the microphone: a wave of 40 Hz that begins at once, with a voice after it
    fn thump() -> Vec<f32> {
        let voice = vowel(24_000, A, |_| 120.0);
        (0..48_000)
            .map(|i| {
                let t = (i as f64 - 9600.0) / RATE;
                let breath = if t > 0.0 {
                    0.6 * (TAU * 40.0 * t).sin() * (-t / 0.05).exp()
                } else {
                    0.0
                };
                breath as f32 + if i >= 24_000 { voice[i - 24_000] * 0.5 } else { 0.0 }
            })
            .collect()
    }

    #[test]
    fn thumps_go_down_and_voices_stay() {
        let x = thump();
        let y = tame(&x, PLOSIVE);
        let off = power(&y[9600..14_400]) - power(&x[9600..14_400]);
        assert!(off < -6.0, "{off} dB");
        assert_eq!(y[..9600], x[..9600]);
        for hertz in [100.0, 180.0, 240.0] {
            let x = speech(8.0, hertz, 4);
            let y = tame(&x, PLOSIVE);
            let off = power(&y) - power(&x);
            assert!(off.abs() < 0.3, "{off} dB of a voice at {hertz} Hz");
        }
    }

    #[test]
    fn switches_never_click() {
        let x: Vec<f32> = (0..96_000).map(|i| (0.3 * (TAU * 100.0 * i as f64 / RATE).sin()) as f32).collect();
        let most = x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        let (mut t, mut l) = (Tamer::new(), Leveller::default());
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        for (n, y) in y.chunks_mut(480).enumerate() {
            let on = n / 9 % 2 == 1;
            t.process(
                y,
                Settings {
                    sharp: on,
                    plosive: on,
                    level: on,
                },
            );
            l.process(y, on);
        }
        let jump = y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        assert!(jump < most * 1.2, "a jump of {jump}, {most} before");
    }

    #[test]
    fn every_voice_ends_up_equally_loud() {
        for loud in [-35.0, -28.0, -20.0, -12.0] {
            for (hertz, seed) in [(110.0, 1), (210.0, 2)] {
                let x = at(&speech(40.0, hertz, seed), loud);
                let got = loudness(&level(&x)[48_000 * 25..]);
                // 12 dB is the most it does.
                let want = (loud + 12.0).min(TARGET);
                assert!((got - want).abs() < 1.5, "{loud} LUFS came out at {got}");
            }
        }
    }

    #[test]
    fn nobody_talking_changes_nothing() {
        let mut noise = Noise(5);
        let mut room = |loud: f64, n: usize| at(&(0..n).map(|_| noise.next() as f32).collect::<Vec<_>>(), loud);
        // A fan alone
        let x = room(-48.0, 48_000 * 20);
        assert_eq!(level(&x), x);
        // After a voice the gain stays where it was, and goes on from there.
        let mut x = at(&speech(20.0, 120.0, 3), -30.0);
        x.extend(room(-60.0, 48_000 * 20));
        let y = level(&x);
        let gain = |n: std::ops::Range<usize>| power(&y[n.clone()]) - power(&x[n]);
        let (early, end) = (gain(48_000 * 21..48_000 * 22), gain(48_000 * 39..48_000 * 40));
        assert!((early - end).abs() < 0.01 && early > 7.0, "{early} dB, then {end} dB");
    }

    #[test]
    fn leveller_is_slow() {
        let x = at(&speech(20.0, 120.0, 3), -30.0);
        let y = level(&x);
        let gains: Vec<f64> = (0..20)
            .map(|s| power(&y[s * 48_000..][..48_000]) - power(&x[s * 48_000..][..48_000]))
            .collect();
        assert!(gains.windows(2).all(|g| g[1] - g[0] < 1.3 && g[0] - g[1] < 3.3), "{gains:?}");
    }

    #[test]
    fn strange_sound_does_no_harm() {
        let mut noise = Noise(3);
        let mut sounds = vec![vec![0.0; 96_000], vec![1.0; 96_000]];
        sounds.push((0..96_000).map(|_| noise.next() as f32).collect());
        sounds.push((0..96_000).map(|i| if i / 300 % 2 == 0 { 1.0 } else { -1.0 }).collect());
        for x in sounds {
            let all = Settings {
                sharp: true,
                plosive: true,
                level: true,
            };
            let y = level(&tame(&x, all));
            assert!(y.iter().all(|y| y.is_finite()) && largest(&y) < 6.0, "{}", largest(&y));
        }
    }

    #[test]
    fn peaks_bend() {
        let mut last = -1.0;
        for i in -4000..=4000 {
            let x = i as f32 / 1000.0;
            let y = soften(x);
            assert!(y >= last && y.abs() <= 0.98);
            assert!(x.abs() > KNEE || y == x);
            last = y;
        }
    }
}
