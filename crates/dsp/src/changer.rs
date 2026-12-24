//! Voice changer: pitch and size of the speaker, each on its own, plus effects.
//! Pieces of about two waves of the voice are laid out again at another distance. They are read while they still come in,
//! so the sound is late by about one wave of the voice and not by a whole piece.
use crate::eq::{Band, Kind as Shape, Section};
use std::f64::consts::{PI, TAU};

const RATE: f64 = 48_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Deep,
    High,
    Chipmunk,
    Kid,
    Monster,
    Demon,
    Robot,
    Android,
    Radio,
    Phone,
    Cave,
    Alien,
    /// Both in semitones: pitch from -12 to 12, formants (the size of the speaker) from -8 to 8
    Custom {
        pitch: f32,
        formant: f32,
    },
}

/// Id for settings files, and English name. The custom voice is not in here, because it needs its two numbers.
pub const ALL: &[(&str, &str)] = &[
    ("deep", "Deep voice"),
    ("high", "High voice"),
    ("chipmunk", "Chipmunk"),
    ("kid", "Kid"),
    ("monster", "Monster"),
    ("demon", "Demon"),
    ("robot", "Robot"),
    ("android", "Android"),
    ("radio", "Radio"),
    ("phone", "Phone"),
    ("cave", "Cave"),
    ("alien", "Alien"),
];
/// In the order of `ALL`
const KINDS: [Kind; 12] = [
    Kind::Deep,
    Kind::High,
    Kind::Chipmunk,
    Kind::Kid,
    Kind::Monster,
    Kind::Demon,
    Kind::Robot,
    Kind::Android,
    Kind::Radio,
    Kind::Phone,
    Kind::Cave,
    Kind::Alien,
];
pub const CUSTOM: &str = "custom";

impl Kind {
    pub fn from_id(id: &str) -> Option<Self> {
        ALL.iter().position(|(i, _)| *i == id).map(|i| KINDS[i])
    }

    pub fn id(&self) -> &'static str {
        KINDS.iter().position(|k| k == self).map_or(CUSTOM, |i| ALL[i].0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub kind: Kind,
    /// From 0 to 1. Less moves pitch, size and effects back towards the real voice.
    pub strength: f32,
}

impl Settings {
    pub fn new(kind: Kind) -> Self {
        Self { kind, strength: 1.0 }
    }
}

/// What a voice is made of. Ratios are 1 and amounts 0 where a part is not used.
#[derive(Debug, Clone, Copy)]
struct Recipe {
    pitch: f64,
    formant: f64,
    /// Hz that every sound is brought to, and how much of the way there
    flat: (f64, f64),
    /// Pitch goes up and down: Hz and semitones
    wobble: (f64, f64),
    /// Second voice: pitch, formant, gain
    layer: (f64, f64, f64),
    /// Hz of the first and last sound that passes, and how much of that filter
    band: (f64, f64, f64),
    drive: f64,
    /// Ring modulator: Hz, share
    ring: (f64, f64),
    /// Seconds, feedback, share
    comb: (f64, f64, f64),
    /// Low shelf at 150 Hz, in dB
    bass: f64,
    /// Gain of the noise while somebody talks
    noise: f64,
    /// Seconds, gain of each repeat
    echo: (f64, f64),
    /// Seconds until it is 60 dB down, share
    reverb: (f64, f64),
    /// Makes up for what the parts above do to the loudness, in dB
    gain: f64,
}

const PLAIN: Recipe = Recipe {
    pitch: 1.0,
    formant: 1.0,
    flat: (110.0, 0.0),
    wobble: (6.0, 0.0),
    layer: (1.0, 1.0, 0.0),
    band: (60.0, 0.0, 1.0),
    drive: 0.0,
    ring: (50.0, 0.0),
    comb: (0.009, 0.0, 0.0),
    bass: 0.0,
    noise: 0.0,
    echo: (0.18, 0.0),
    reverb: (1.0, 0.0),
    gain: 0.0,
};

impl Recipe {
    fn new(s: &Settings) -> Self {
        let semitones = |x: f32, most: f32| {
            let x = if x.is_finite() { x.clamp(-most, most) } else { 0.0 };
            2f64.powf(x as f64 / 12.0)
        };
        let shift = |pitch, formant| Self { pitch, formant, ..PLAIN };
        let full = match s.kind {
            Kind::Deep => Self {
                gain: 1.1,
                bass: 2.0,
                ..shift(0.8, 0.9)
            },
            Kind::High => Self {
                gain: 2.2,
                band: (130.0, 0.0, 1.0),
                ..shift(1.7, 1.18)
            },
            Kind::Chipmunk => Self {
                gain: 2.2,
                ..shift(2.0, 1.45)
            },
            Kind::Kid => Self {
                gain: 2.2,
                ..shift(1.8, 1.3)
            },
            Kind::Monster => Self {
                gain: -0.5,
                drive: 2.0,
                ring: (30.0, 0.15),
                ..shift(0.6, 0.75)
            },
            Kind::Demon => Self {
                gain: 0.3,
                layer: (0.5, 0.78, 0.5),
                reverb: (1.2, 0.15),
                ..shift(0.7, 0.78)
            },
            Kind::Robot => Self {
                gain: -0.8,
                flat: (110.0, 1.0),
                comb: (0.009, 0.5, 0.4),
                ..PLAIN
            },
            Kind::Android => Self {
                gain: 3.5,
                ring: (50.0, 0.4),
                comb: (0.007, 0.5, 0.35),
                ..PLAIN
            },
            Kind::Radio => Self {
                gain: 1.9,
                band: (400.0, 2800.0, 1.0),
                drive: 4.0,
                noise: 0.0056,
                ..PLAIN
            },
            Kind::Phone => Self {
                gain: 1.8,
                band: (300.0, 3400.0, 1.0),
                drive: 1.5,
                ..PLAIN
            },
            Kind::Cave => Self {
                gain: -1.6,
                echo: (0.18, 0.25),
                reverb: (1.8, 0.3),
                ..shift(0.95, 0.95)
            },
            Kind::Alien => Self {
                gain: 3.0,
                wobble: (5.5, 0.7),
                layer: (1.5, 1.12, 0.45),
                ring: (85.0, 0.2),
                comb: (0.0043, 0.45, 0.3),
                ..shift(1.2, 0.84)
            },
            Kind::Custom { pitch, formant } => Self {
                gain: if (pitch, formant) == (0.0, 0.0) { 0.0 } else { 1.5 },
                ..shift(semitones(pitch, 12.0), semitones(formant, 8.0))
            },
        };
        let s = if s.strength.is_finite() {
            s.strength.clamp(0.0, 1.0) as f64
        } else {
            1.0
        };
        Self {
            pitch: full.pitch.powf(s),
            formant: full.formant.powf(s),
            flat: (full.flat.0, full.flat.1 * s),
            wobble: (full.wobble.0, full.wobble.1 * s),
            layer: (full.layer.0.powf(s), full.layer.1.powf(s), full.layer.2 * s),
            band: (full.band.0, full.band.1, full.band.2 * s),
            drive: full.drive * s,
            ring: (full.ring.0, full.ring.1 * s),
            comb: (full.comb.0, full.comb.1, full.comb.2 * s),
            bass: full.bass * s,
            noise: full.noise * s,
            echo: (full.echo.0, full.echo.1 * s),
            reverb: (full.reverb.0, full.reverb.1 * s),
            gain: full.gain * s,
        }
    }

    /// Whether the voice has to be taken apart. Without that nothing makes it late.
    fn moves(&self) -> bool {
        self.pitch != 1.0 || self.formant != 1.0 || self.flat.1 != 0.0 || self.wobble.1 != 0.0 || self.layer.2 != 0.0
    }
}

/// Samples kept. A piece reaches back by at most six waves of the lowest voice.
const SIZE: usize = 8192;
/// Samples from one look at the pitch to the next, 5 ms
const LOOK: usize = 240;
/// Every fourth sample is enough to find the pitch.
const PART: usize = 4;
const TAPS: usize = 33;
const WINDOW: usize = 200;
/// Shortest and longest wave, 400 and 70 Hz
const SHORT: usize = 30;
const LONG: usize = 172;
const LAGS: usize = LONG - SHORT + 1;
const PAST: usize = WINDOW + LONG;
/// Looks at the pitch for which it stays after the last clear one, 30 ms
const KEEP: usize = 6;
/// Length in samples to work with where there is no wave, as in "s" and "t"
const NONE: f64 = 240.0;
/// Values at a quarter of the rate that can be looked back on, and the room to put them in
const KNOWN: usize = 1024;
const ROOM: usize = 4096;

/// The sound of the last moments, and the length of the waves in it
pub(crate) struct Tracker {
    sound: Box<[f32; SIZE]>,
    /// Samples taken so far
    count: i64,
    taps: [f32; TAPS],
    bass: f32,
    /// Without bass, for the low pass, and after it at a quarter of the rate
    light: [f32; TAPS],
    low: Box<[f32; ROOM]>,
    /// End of what is known in `low`
    end: usize,
    pub voiced: bool,
    /// Samples
    pub period: f64,
    keep: usize,
}

impl Tracker {
    pub fn new() -> Self {
        let mut taps = std::array::from_fn(|i| (0.5 - 0.5 * (TAU * (i + 1) as f64 / (TAPS + 1) as f64).cos()) as f32);
        let sum: f32 = taps.iter().sum();
        taps.iter_mut().for_each(|t| *t /= sum);
        Self {
            sound: Box::new([0.0; SIZE]),
            count: 0,
            taps,
            bass: 0.0,
            light: [0.0; TAPS],
            low: Box::new([0.0; ROOM]),
            end: KNOWN,
            voiced: false,
            period: NONE,
            keep: 0,
        }
    }

    fn reset(&mut self) {
        self.sound.fill(0.0);
        self.count = 0;
        self.bass = 0.0;
        self.light = [0.0; TAPS];
        self.low.fill(0.0);
        self.end = KNOWN;
        self.voiced = false;
        self.period = NONE;
        self.keep = 0;
    }

    /// Place of the newest sample
    fn now(&self) -> f64 {
        (self.count - 1) as f64
    }

    /// Finds the pitch only if `look`. True after a new look.
    pub fn push(&mut self, x: f32, look: bool) -> bool {
        self.sound[self.count as usize % SIZE] = x;
        self.bass += (x - self.bass) * 0.0078; // one pole at 60 Hz
        if self.bass.abs() < 1e-20 {
            self.bass = 0.0;
        }
        self.light[self.count as usize % TAPS] = x - self.bass;
        self.count += 1;
        let count = self.count as usize;
        if count.is_multiple_of(PART) {
            let (new, old) = self.light.split_at(count % TAPS);
            let y = old.iter().chain(new).zip(&self.taps).map(|(x, t)| x * t).sum();
            if self.end == ROOM {
                self.low.copy_within(ROOM - KNOWN.., 0);
                self.end = KNOWN;
            }
            self.low[self.end] = y;
            self.end += 1;
        }
        let looked = look && count.is_multiple_of(LOOK);
        if looked {
            self.look();
        }
        looked
    }

    fn look(&mut self) {
        let least = if self.voiced { 0.45 } else { 0.6 };
        match self.wave().filter(|(_, clear)| *clear > least) {
            Some((period, _)) => {
                self.voiced = true;
                self.period = period;
                self.keep = KEEP;
            }
            None if self.keep > 0 => self.keep -= 1,
            None => {
                self.voiced = false;
                self.period = NONE;
            }
        }
    }

    /// Length of a wave in samples and how alike two of them are, from 0 to 1
    fn wave(&self) -> Option<(f64, f32)> {
        let low = &self.low[self.end - PAST..self.end];
        let now = &low[LONG..];
        let power = dot(now, now);
        // Nothing below -60 dB is a voice.
        if power < WINDOW as f32 * 1e-6 {
            return None;
        }
        let mut alike = [0f32; LAGS];
        let mut other = dot(&low[LONG - SHORT..][..WINDOW], &low[LONG - SHORT..][..WINDOW]);
        for (i, a) in alike.iter_mut().enumerate() {
            let start = LONG - SHORT - i;
            if i > 0 {
                other += low[start].powi(2) - low[start + WINDOW].powi(2);
            }
            *a = dot(now, &low[start..][..WINDOW]) / (power * other.max(1e-9)).sqrt();
        }
        let (mut at, most) = alike.iter().enumerate().fold((0, 0f32), |m, (i, a)| if *a > m.1 { (i, *a) } else { m });
        // Two waves are as alike as one, so the first good place counts.
        let top = |i: &usize| alike[*i] >= alike[i - 1] && alike[*i] > alike[i + 1] && alike[*i] > 0.9 * most;
        if let Some(i) = (1..LAGS - 1).find(top) {
            at = i;
        }
        let mut lag = (SHORT + at) as f64;
        if at > 0 && at < LAGS - 1 {
            lag += crest([alike[at - 1], alike[at], alike[at + 1]]);
        }
        Some((lag * PART as f64, most))
    }

    /// Place of the loudest moment within the wave before `limit`, where the throat closes
    fn pulse(&self, limit: f64) -> f64 {
        let n = (self.period / PART as f64) as usize;
        let last = self.end - 2 - ((self.time(self.end - 2) - limit).max(0.0) / PART as f64).ceil() as usize;
        let near = |i: usize| self.low[i - 1..=i + 1].iter().map(|x| x * x).sum::<f32>();
        let best = (last - n..=last).max_by(|a, b| near(*a).total_cmp(&near(*b)));
        self.time(best.unwrap_or(last)).min(limit)
    }

    /// Place in `sound` of a value in `low`
    fn time(&self, i: usize) -> f64 {
        self.count as f64 - (self.count % PART as i64) as f64 - 1.0 - (TAPS / 2) as f64 - (PART * (self.end - 1 - i)) as f64
    }

    /// The place about `far` after `place` where the wave looks the same as there. The pitch is known for some time ago
    /// and as a mean, so steps of one wave would drift through the waves of a voice that sings.
    fn alike(&self, place: f64, far: f64) -> f64 {
        const LEAST: usize = 48;
        let guess = far / PART as f64;
        let reach = (guess * SLACK).ceil() as usize + 1;
        let middle = guess.round() as usize;
        let n = ((1.5 * self.period / PART as f64) as usize).max(LEAST) / 8 * 8;
        // The wave around the new place, as much of it as there is
        let past = ((self.time(self.end - 1) - (place + far + self.period / 2.0)).max(0.0) / PART as f64) as usize;
        let last = self.end - past.min(KNOWN / 4);
        let new = &self.low[last - n..last];
        let mut best = (0usize, 0f32);
        let mut all = [0f32; 64];
        let first = middle - reach;
        let lags = (2 * reach + 1).min(all.len());
        for (i, a) in all[..lags].iter_mut().enumerate() {
            let old = &self.low[last - n - first - i..][..n];
            *a = dot(new, old) / (dot(old, old) + 1e-9).sqrt();
            if *a > best.1 {
                best = (i, *a);
            }
        }
        let i = best.0;
        if i == 0 || i + 1 >= lags {
            return place + far;
        }
        let lag = (first + i) as f64 + crest([all[i - 1], all[i], all[i + 1]]);
        place + lag.clamp(guess * (1.0 - SLACK), guess * (1.0 + SLACK)) * PART as f64
    }

    /// The sound between samples, a cubic through the four around `at`
    #[inline(always)]
    fn read(&self, at: f64) -> f32 {
        let i = at.floor();
        let t = (at - i) as f32;
        let i = i as i64 as usize;
        let x = |n: usize| self.sound[i.wrapping_add(n).wrapping_sub(1) % SIZE];
        let [a, b, c, d] = [x(0), x(1), x(2), x(3)];
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    }
}

/// Where between three values the highest point is, from -0.5 to 0.5
fn crest(x: [f32; 3]) -> f64 {
    let [a, b, c] = x.map(f64::from);
    let bend = a - 2.0 * b + c;
    if bend < 0.0 {
        (0.5 * (a - c) / bend).clamp(-0.5, 0.5)
    } else {
        0.0
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sums = [0f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            sums[i] += a[i] * b[i];
        }
    }
    sums.iter().sum()
}

/// A piece of the voice that sounds now
#[derive(Clone, Copy, Default)]
struct Grain {
    at: f64,
    step: f64,
    gain: f32,
    left: u32,
    /// The window is a cosine, made from its last two values.
    window: [f64; 2],
    turn: f64,
}

const GRAINS: usize = 16;
/// How much longer or shorter than expected a wave may be
const SLACK: f64 = 0.06;

/// One voice made of grains
struct Speaker {
    /// Middle of the last grain in the real voice, if that was a wave
    place: Option<f64>,
    /// Middle of the next grain
    next: f64,
    grains: [Grain; GRAINS],
    count: usize,
}

impl Speaker {
    fn new() -> Self {
        Self {
            place: None,
            next: 0.0,
            grains: [Grain::default(); GRAINS],
            count: 0,
        }
    }

    fn reset(&mut self, t: &Tracker) {
        self.place = None;
        self.next = t.now();
        self.count = 0;
    }

    /// `distance`: samples from one wave of the new voice to the next
    #[inline(always)]
    fn step(&mut self, t: &Tracker, distance: f64, formant: f64) -> f32 {
        let half = t.period / formant;
        let now = t.now();
        if now >= self.next - half {
            self.start(t, distance, formant, half);
        }
        let mut y = 0.0;
        let mut i = 0;
        while i < self.count {
            let g = &mut self.grains[i];
            y += g.gain * (0.5 + 0.5 * g.window[1]) as f32 * t.read(g.at);
            g.at += g.step;
            g.window = [g.window[1], g.turn * g.window[1] - g.window[0]];
            g.left -= 1;
            if g.left == 0 {
                self.count -= 1;
                self.grains[i] = self.grains[self.count];
            } else {
                i += 1;
            }
        }
        y
    }

    #[cold]
    fn start(&mut self, t: &Tracker, distance: f64, formant: f64, mut half: f64) {
        let now = t.now();
        // The voice just got lower, so this one should have begun already. A shorter one fades in without a click.
        if now - (self.next - half) >= 1.0 {
            half = (self.next - now).max(half / 2.0);
            self.next = now + half;
        }
        // Far enough back that the end of the grain, read faster or slower than it comes in, is there in time
        let limit = self.next - t.period * (1.0 - 1.0 / formant).abs() - 2.0;
        // Without a wave to keep together, noise needs no marks. Pieces read at their own speed do not add up as waves do but
        // as noise, and twice as many of them keep the level steady.
        let place = t.voiced.then(|| match self.place {
            Some(p) if limit - p < 2.5 * LONG as f64 * PART as f64 => {
                let waves = ((limit - p) / (t.period * (1.0 + SLACK))).floor();
                match waves {
                    1.0.. => t.alike(p, waves * t.period),
                    _ => p,
                }
            }
            _ => t.pulse(limit),
        });
        self.place = place;
        let (at, distance, gain) = match (place, (formant - 1.0).abs() < 0.04) {
            (Some(p), _) => (p, distance, (distance * formant / t.period).sqrt()),
            (None, true) => (limit, t.period / formant, 1.0),
            (None, false) => (limit, t.period / formant / 2.0, 0.816),
        };
        let from = now - self.next;
        if self.count < GRAINS {
            self.grains[self.count] = Grain {
                at: at + from * formant,
                step: formant,
                gain: gain as f32,
                left: (half - from).floor() as u32 + 1,
                window: [(PI * (from - 1.0) / half).cos(), (PI * from / half).cos()],
                turn: 2.0 * (PI / half).cos(),
            };
            self.count += 1;
        }
        self.next += distance;
    }
}

/// Sound from a while ago
struct Delay {
    sound: Vec<f32>,
    at: usize,
}

impl Delay {
    fn new(size: usize) -> Self {
        Self {
            sound: vec![0.0; size],
            at: 0,
        }
    }

    fn get(&self, back: usize) -> f32 {
        let n = self.sound.len();
        self.sound[(self.at + n - back.clamp(1, n)) % n]
    }

    fn put(&mut self, x: f32) {
        // Decaying to denormal numbers would cost far more CPU than real sound.
        self.sound[self.at] = if x.abs() < 1e-15 { 0.0 } else { x };
        self.at = (self.at + 1) % self.sound.len();
    }
}

const LINES: usize = 8;
/// Samples, without a common divisor, so that the echoes never fall together
const LENGTHS: [usize; LINES] = [1009, 1201, 1409, 1613, 1867, 2053, 2281, 2503];
const SPREAD: [usize; 2] = [241, 613];

/// A room: eight echoes that feed each other
struct Reverb {
    lines: [Delay; LINES],
    spread: [Delay; 2],
    dark: [f32; LINES],
    gains: [f32; LINES],
    level: f32,
}

impl Reverb {
    fn new() -> Self {
        Self {
            lines: LENGTHS.map(Delay::new),
            spread: SPREAD.map(Delay::new),
            dark: [0.0; LINES],
            gains: [0.0; LINES],
            level: 0.0,
        }
    }

    fn start(&mut self, seconds: f64) {
        self.lines.iter_mut().chain(&mut self.spread).for_each(|l| l.sound.fill(0.0));
        self.dark = [0.0; LINES];
        self.gains = LENGTHS.map(|n| 10f64.powf(-3.0 * n as f64 / RATE / seconds) as f32);
        let kept = self.gains.iter().map(|g| g * g).sum::<f32>() / LINES as f32;
        self.level = (1.0 - kept).sqrt();
    }

    fn step(&mut self, mut x: f32) -> f32 {
        for (d, n) in self.spread.iter_mut().zip(SPREAD) {
            let old = d.get(n);
            let new = x + 0.6 * old;
            d.put(new);
            x = old - 0.6 * new;
        }
        for (i, dark) in self.dark.iter_mut().enumerate() {
            // Walls take more of the high tones: one pole at 4.5 kHz.
            *dark += (self.lines[i].get(LENGTHS[i]) * self.gains[i] - *dark) * 0.45;
        }
        let y = self.dark;
        let sum: f32 = y.iter().sum::<f32>();
        for (i, l) in self.lines.iter_mut().enumerate() {
            l.put(x + y[i] - sum * (2.0 / LINES as f32));
        }
        let signs = y.iter().enumerate().map(|(i, y)| if i % 2 == 0 { *y } else { -y });
        signs.sum::<f32>() * self.level
    }
}

/// A tone for the effects, always between -1 and 1
#[derive(Default)]
struct Wave(f64);

impl Wave {
    fn step(&mut self, hertz: f64) -> f64 {
        self.0 = (self.0 + hertz / RATE).fract();
        (TAU * self.0).sin()
    }
}

type Filter = (Option<Section>, [[f64; 1]; 2]);

fn filter(f: &mut Filter, x: f64) -> f64 {
    let Some(s) = &f.0 else { return x };
    let y = s.run(&mut f.1, [x])[0];
    for z in &mut f.1 {
        if z[0].abs() < 1e-30 {
            z[0] = 0.0;
        }
    }
    y
}

/// A whole voice with its effects
struct Unit {
    recipe: Recipe,
    moves: bool,
    speakers: [Speaker; 2],
    /// Low and high end, before and after the drive
    ends: [[Filter; 2]; 2],
    bass: Filter,
    wobble: Wave,
    ring: Wave,
    comb: Delay,
    echo: Delay,
    reverb: Reverb,
    seed: u32,
    /// Loudness, and from 0 to 1 whether somebody talks
    level: f32,
    talk: f32,
    gain: f32,
}

impl Unit {
    fn new() -> Self {
        Self {
            recipe: PLAIN,
            moves: false,
            speakers: [Speaker::new(), Speaker::new()],
            ends: [[(None, [[0.0]; 2]); 2]; 2],
            bass: (None, [[0.0]; 2]),
            wobble: Wave::default(),
            ring: Wave::default(),
            comb: Delay::new(512),
            echo: Delay::new(9600),
            reverb: Reverb::new(),
            seed: 1,
            level: 0.0,
            talk: 0.0,
            gain: 1.0,
        }
    }

    fn start(&mut self, recipe: Recipe, t: &Tracker) {
        let r = recipe;
        self.recipe = r;
        self.moves = r.moves();
        self.speakers.iter_mut().for_each(|s| s.reset(t));
        let section = |kind, frequency: f64, gain, on| {
            let band = Band {
                enabled: on,
                q: 0.707,
                frequency,
                gain,
                kind,
            };
            (Section::new(&band, RATE), [[0.0]; 2])
        };
        let ends = [
            section(Shape::HighPass, r.band.0, 0.0, r.band.0 > 0.0),
            section(Shape::LowPass, r.band.1, 0.0, r.band.1 > 0.0),
        ];
        self.ends = [ends, if r.band.1 > 0.0 { ends } else { [(None, [[0.0]; 2]); 2] }];
        self.bass = section(Shape::LowShelf, 150.0, r.bass, true);
        self.wobble = Wave::default();
        self.ring = Wave::default();
        self.level = 0.0;
        self.talk = 0.0;
        self.gain = crate::db(r.gain) as f32;
        if r.comb.2 > 0.0 {
            self.comb.sound.fill(0.0);
        }
        if r.echo.1 > 0.0 {
            self.echo.sound.fill(0.0);
        }
        if r.reverb.1 > 0.0 {
            self.reverb.start(r.reverb.0);
        }
    }

    fn step(&mut self, t: &Tracker, input: f32) -> f32 {
        let r = &self.recipe;
        let mut y = input;
        if self.moves {
            let mut pitch = r.pitch;
            if r.wobble.1 > 0.0 {
                pitch *= 1.0 + 0.0578 * r.wobble.1 * self.wobble.step(r.wobble.0);
            }
            let mut distance = t.period / pitch;
            if r.flat.1 > 0.0 {
                distance *= (RATE / r.flat.0 / t.period).powf(r.flat.1);
            }
            y = self.speakers[0].step(t, distance, r.formant);
            if r.layer.2 > 0.0 {
                let distance = distance * r.pitch / r.layer.0;
                y += r.layer.2 as f32 * self.speakers[1].step(t, distance, r.layer.1);
            }
        }
        let band = |ends: &mut [Filter; 2], y: f32| {
            let x = y as f64;
            let z = ends.iter_mut().fold(x, |x, f| filter(f, x));
            (x + (z - x) * r.band.2) as f32
        };
        y = band(&mut self.ends[0], y);
        if r.drive > 0.0 {
            let k = 1.0 + r.drive as f32;
            y = (k * y).tanh() / k.sqrt();
            y = band(&mut self.ends[1], y);
        }
        if r.ring.1 > 0.0 {
            let share = r.ring.1 as f32;
            y *= 1.0 - share + share * self.ring.step(r.ring.0) as f32;
        }
        if r.comb.2 > 0.0 {
            let (feedback, share) = (r.comb.1 as f32, r.comb.2 as f32);
            let z = y + feedback * self.comb.get((r.comb.0 * RATE) as usize);
            self.comb.put(z);
            y += share * (z - y);
        }
        y = filter(&mut self.bass, y as f64) as f32;
        if r.noise > 0.0 {
            let top = input.abs();
            self.level = if top > self.level { top } else { self.level * 0.9986 }; // back in 15 ms
            let (goal, speed) = if self.level > 0.01 { (1.0, 0.004) } else { (0.0, 0.0004) };
            self.talk += (goal - self.talk) * speed;
            if self.talk < 1e-6 {
                self.talk = 0.0;
            }
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            y += self.talk * r.noise as f32 * 1.73 * (self.seed as i32 as f32 / i32::MAX as f32);
        }
        if r.echo.1 > 0.0 {
            y += r.echo.1 as f32 * self.echo.get((r.echo.0 * RATE) as usize);
            self.echo.put(y);
        }
        if r.reverb.1 > 0.0 {
            y += r.reverb.1 as f32 * self.reverb.step(y);
        }
        y * self.gain
    }
}

/// Samples a new voice runs along before it is heard, and samples to fade over to it
const WARM: usize = 2400;
const FADE: usize = 960;

pub struct Changer {
    tracker: Tracker,
    units: [Unit; 2],
    /// Which of `units` is heard
    unit: usize,
    now: Option<Settings>,
    /// What it changes to while `change` runs
    next: Option<Settings>,
    wanted: Option<Settings>,
    /// Samples since the change began, 0 when there is none
    change: usize,
}

impl Default for Changer {
    fn default() -> Self {
        Self::new()
    }
}

impl Changer {
    pub fn new() -> Self {
        Self {
            tracker: Tracker::new(),
            units: [Unit::new(), Unit::new()],
            unit: 0,
            now: None,
            next: None,
            wanted: None,
            change: 0,
        }
    }

    /// The change is heard after 50 ms, faded in. During one, only the newest wish counts.
    pub fn set(&mut self, settings: Option<Settings>) {
        self.wanted = settings;
    }

    /// True when sound passes unchanged.
    pub fn idle(&self) -> bool {
        self.now.is_none() && self.wanted.is_none() && self.change == 0
    }

    pub fn process(&mut self, sound: &mut [[f32; 1]]) {
        if self.idle() {
            return;
        }
        for [x] in sound {
            if self.change == 0 && self.wanted != self.now {
                self.begin();
            }
            // The next pieces of sound pass through here unchanged once it is off.
            if self.change == 0 && self.now.is_none() {
                continue;
            }
            let dry = if x.is_finite() { *x } else { 0.0 };
            let look = self.now.is_some() && self.units[self.unit].moves || self.next.is_some() && self.units[1 - self.unit].moves;
            self.tracker.push(dry, look);
            let t = &self.tracker;
            let mut y = match self.now {
                Some(_) => self.units[self.unit].step(t, dry),
                None => dry,
            };
            if self.change > 0 {
                let new = match self.next {
                    Some(_) => self.units[1 - self.unit].step(t, dry),
                    None => dry,
                };
                let part = self.change.saturating_sub(WARM) as f32 / FADE as f32;
                y += (new - y) * part;
                self.change += 1;
                if self.change > WARM + FADE {
                    self.now = self.next.take();
                    self.unit = 1 - self.unit;
                    self.change = 0;
                }
            }
            *x = y;
        }
    }

    #[cold]
    fn begin(&mut self) {
        self.next = self.wanted;
        self.change = 1;
        if self.now.is_none() {
            self.tracker.reset();
        }
        match &self.next {
            Some(s) => self.units[1 - self.unit].start(Recipe::new(s), &self.tracker),
            None => self.change = WARM,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const A: [(f64, f64); 4] = [(700.0, 80.0), (1220.0, 90.0), (2600.0, 120.0), (3500.0, 200.0)];

    /// Noise between -1 and 1
    pub struct Noise(pub u32);

    impl Noise {
        pub fn next(&mut self) -> f64 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            self.0 as i32 as f64 / i32::MAX as f64
        }
    }

    fn resonate(x: &mut [f64], (hertz, width): (f64, f64)) {
        let r = (-PI * width / RATE).exp();
        let (a, b) = (2.0 * r * (TAU * hertz / RATE).cos(), -r * r);
        let mut z = [0.0; 2];
        for x in x {
            let y = *x * (1.0 - a - b) + a * z[0] + b * z[1];
            *x = y;
            z = [y, z[0]];
        }
    }

    /// Pulses of a throat through four formants, with peaks at 0.4
    pub fn vowel(n: usize, formants: [(f64, f64); 4], pitch: impl Fn(f64) -> f64) -> Vec<f32> {
        let (mut phase, mut old) = (0f64, 0.0);
        let mut x: Vec<f64> = (0..n)
            .map(|i| {
                phase = (phase + pitch(i as f64 / RATE) / RATE).fract();
                let open = if phase < 0.6 {
                    (PI * phase / 0.6).sin().powi(2) * phase / 0.6
                } else {
                    0.0
                };
                let y = open - old;
                old = open;
                y
            })
            .collect();
        formants.iter().for_each(|f| resonate(&mut x, *f));
        let top = x.iter().fold(0f64, |m, v| m.max(v.abs()));
        x.iter().map(|v| (v / top * 0.4) as f32).collect()
    }

    /// Syllables with a melody, an "s" before every third one, and a pause after every eighth
    pub fn speech(seconds: f64, pitch: f64, seed: u32) -> Vec<f32> {
        const VOWELS: [[f64; 4]; 4] = [
            [700.0, 1220.0, 2600.0, 3500.0],
            [300.0, 2200.0, 2900.0, 3600.0],
            [450.0, 900.0, 2500.0, 3400.0],
            [550.0, 1800.0, 2550.0, 3500.0],
        ];
        let mut noise = Noise(seed);
        let mut out = vec![];
        let mut n = 0;
        while out.len() < (seconds * RATE) as usize {
            let v = VOWELS[(n + seed as usize) % 4];
            let long = 7200 + (noise.next().abs() * 4800.0) as usize;
            let (rise, base, loud) = (noise.next() * 0.2, 1.0 + noise.next() * 0.12, 0.6 + noise.next().abs() * 0.4);
            let formants = [(v[0], 80.0), (v[1], 90.0), (v[2], 130.0), (v[3], 200.0)];
            if n % 3 == 1 {
                let mut s: Vec<f64> = (0..4800).map(|i| noise.next() * (PI * i as f64 / 4800.0).sin()).collect();
                resonate(&mut s, (6500.0, 2500.0));
                out.extend(s.iter().map(|x| (x * 0.25) as f32));
            }
            let x = vowel(long, formants, |t| pitch * base * (1.0 + rise * t * RATE / long as f64));
            let shape = |i: usize| ((i.min(long - i) as f64 / 1200.0).min(1.0) * loud) as f32;
            out.extend(x.iter().enumerate().map(|(i, x)| x * shape(i)));
            n += 1;
            let pause = if n % 8 == 0 { 28_800 } else { 1200 };
            out.extend((0..pause).map(|_| (noise.next() * 0.0003) as f32));
        }
        out.truncate((seconds * RATE) as usize);
        out
    }

    pub fn power(x: &[f32]) -> f64 {
        10.0 * (x.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / x.len() as f64 + 1e-20).log10()
    }

    pub fn largest(x: &[f32]) -> f32 {
        x.iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    fn run(kind: Option<Kind>, x: &[f32], block: usize) -> Vec<f32> {
        let mut c = Changer::new();
        c.set(kind.map(Settings::new));
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        y.chunks_mut(block).for_each(|y| c.process(y));
        y.into_flattened()
    }

    /// How alike `x` is to itself `lag` samples later
    fn alike(x: &[f32], lag: usize) -> f64 {
        const N: usize = 9600;
        let (a, b) = (&x[..N], &x[lag..][..N]);
        let sum = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| *a as f64 * *b as f64).sum::<f64>();
        sum(a, b) / (sum(a, a) * sum(b, b)).sqrt()
    }

    /// Hz, from the first lag at which the sound is like itself
    fn pitch_of(x: &[f32]) -> f64 {
        let all: Vec<f64> = (60..1000).map(|lag| alike(x, lag)).collect();
        let most = all.iter().copied().fold(0.0, f64::max);
        let i = (1..all.len() - 1)
            .find(|i| all[*i] > 0.93 * most && all[*i] >= all[i - 1] && all[*i] > all[i + 1])
            .expect("a pitch");
        let bend = (all[i - 1] - all[i + 1]) / (all[i - 1] - 2.0 * all[i] + all[i + 1]) / 2.0;
        RATE / (60.0 + i as f64 + bend)
    }

    /// Peaks of the smooth spectrum, by linear prediction at 12 kHz
    fn formants_of(x: &[f32]) -> Vec<f64> {
        const N: usize = 13;
        const HALF: usize = 48;
        // Everything below 5.5 kHz
        let tap = |j: usize| {
            let t = j as f64 - HALF as f64;
            let sinc = if t == 0.0 {
                1.0
            } else {
                (PI * t * 11.0 / 48.0).sin() / (PI * t * 11.0 / 48.0)
            };
            sinc * (0.5 + 0.5 * (PI * t / (HALF + 1) as f64).cos())
        };
        let taps: Vec<f64> = (0..=2 * HALF).map(tap).collect();
        let low: Vec<f64> = x
            .windows(taps.len())
            .step_by(4)
            .map(|x| x.iter().zip(&taps).map(|(x, t)| *x as f64 * t).sum())
            .collect();
        // Twice the slope of a voice, so that high formants count as much as low ones
        let flat = |x: &[f64]| x.windows(2).map(|x| x[1] - 0.95 * x[0]).collect::<Vec<_>>();
        let mut y = flat(&flat(&low));
        let n = y.len();
        y.iter_mut()
            .enumerate()
            .for_each(|(i, y)| *y *= 0.5 - 0.5 * (TAU * i as f64 / n as f64).cos());
        let r: Vec<f64> = (0..=N).map(|k| (k..y.len()).map(|i| y[i] * y[i - k]).sum::<f64>()).collect();
        let (mut a, mut e) = (vec![1.0], r[0] * 1.0001);
        for i in 1..=N {
            let k = -(0..i).map(|j| a[j] * r[i - j]).sum::<f64>() / e;
            let old = a.clone();
            a.push(0.0);
            a[1..].iter_mut().zip(old.iter().rev()).for_each(|(a, o)| *a += k * o);
            e *= 1.0 - k * k;
        }
        let height = |hertz: f64| {
            let w = TAU * hertz / 12_000.0;
            let (re, im) = a.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, a)| {
                (re + a * (w * i as f64).cos(), im + a * (w * i as f64).sin())
            });
            1.0 / (re * re + im * im)
        };
        let h: Vec<f64> = (0..500).map(|i| height(200.0 + 10.0 * i as f64)).collect();
        (1..499)
            .filter(|i| h[*i] > h[i - 1] && h[*i] > h[i + 1])
            .map(|i| 200.0 + 10.0 * i as f64)
            .collect()
    }

    const MOVED: [Kind; 6] = [
        Kind::Deep,
        Kind::High,
        Kind::Chipmunk,
        Kind::Kid,
        Kind::Custom { pitch: -7.0, formant: -3.0 },
        Kind::Custom { pitch: 5.0, formant: 0.0 },
    ];

    /// Samples by which `y` is later than `x`, by their loudness over time
    fn late(x: &[f32], y: &[f32]) -> f64 {
        let outline = |x: &[f32]| {
            let mut level = 0f64;
            let y: Vec<f64> = x
                .iter()
                .map(|x| {
                    level += ((x.abs() as f64) - level) * 0.004;
                    level
                })
                .collect();
            let mean = y.iter().sum::<f64>() / y.len() as f64;
            y.iter().map(|y| y - mean).collect::<Vec<_>>()
        };
        let (a, b) = (outline(x), outline(y));
        let same = |lag: usize| a.iter().zip(&b[lag..]).step_by(8).map(|(a, b)| a * b).sum::<f64>();
        (0..2400).step_by(8).max_by(|a, b| same(*a).total_cmp(&same(*b))).expect("not empty") as f64
    }

    #[test]
    fn ids_are_all_there() {
        for ((id, name), kind) in ALL.iter().zip(KINDS) {
            assert_eq!(Kind::from_id(id), Some(kind));
            assert_eq!(kind.id(), *id);
            assert!(!name.is_empty());
        }
        assert_eq!(Kind::from_id("nobody"), None);
        assert_eq!(Kind::Custom { pitch: 1.0, formant: 0.0 }.id(), CUSTOM);
    }

    #[test]
    fn pitch_goes_where_it_should() {
        for hertz in [100.0, 180.0, 240.0] {
            let x = vowel(60_000, A, |_| hertz);
            for kind in MOVED {
                let y = run(Some(kind), &x, 480);
                let off = pitch_of(&y[36_000..]) / hertz / Recipe::new(&Settings::new(kind)).pitch;
                assert!((off - 1.0).abs() < 0.01, "{kind:?} at {hertz} Hz: {off} of the pitch");
                let wave = (48_000.0 / pitch_of(&y[36_000..])).round() as usize;
                assert!(alike(&y[36_000..], wave) > 0.97, "{kind:?} at {hertz} Hz is rough");
            }
        }
    }

    /// The melody goes up and down, so that every part of the spectrum has a sound in it at some time.
    #[test]
    fn formants_go_where_they_should() {
        for hertz in [100.0, 180.0, 240.0] {
            let melody = move |t: f64| hertz * (1.0 + 0.2 * (TAU * 3.0 * t).sin());
            let x = vowel(96_000, A, melody);
            for kind in MOVED {
                let y = run(Some(kind), &x, 480);
                let found = formants_of(&y[32_000..]);
                // Tones far apart pull the peaks towards them, in a real voice of that pitch as well. So a peak may also be
                // where it is in a voice made with these formants from the start.
                let Recipe { pitch, formant: ratio, .. } = Recipe::new(&Settings::new(kind));
                let made = vowel(96_000, A.map(|(f, w)| (f * ratio, w * ratio)), |t| melody(t) * pitch);
                let made = formants_of(&made[32_000..]);
                // The fourth is too weak to be found in the real voice already.
                for want in A[..3].iter().map(|(f, _)| f * ratio) {
                    let near = |all: &[f64], want: f64| all.iter().map(|f| (f / want - 1.0).abs()).fold(f64::MAX, f64::min);
                    let same = made.iter().copied().min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()));
                    let off = near(&found, want).min(near(&found, same.expect("a peak")));
                    assert!(off < 0.08, "{kind:?} at {hertz} Hz: nothing near {want} in {found:?}");
                }
            }
        }
    }

    /// Follows a melody: the pitch of the new voice against that of the old one, 5 ms by 5 ms.
    #[test]
    fn melody_stays() {
        let track = |x: &[f32]| {
            let mut t = Tracker::new();
            x.iter()
                .filter_map(|x| t.push(*x, true).then_some((t.voiced, t.period)))
                .collect::<Vec<_>>()
        };
        for (hertz, kind) in [(125.0, Kind::Deep), (180.0, Kind::Deep), (125.0, Kind::Kid), (170.0, Kind::Kid)] {
            let ratio = Recipe::new(&Settings::new(kind)).pitch;
            let x = vowel(192_000, A, |t| hertz * (1.0 + 0.2 * (TAU * 2.0 * t).sin()));
            let y = run(Some(kind), &x, 480);
            let (a, b) = (track(&x), track(&y));
            let good = |late: usize| {
                let off = a[100..].iter().zip(&b[100 + late..]).map(|(a, b)| 1200.0 * (a.1 / b.1 / ratio).log2());
                off.filter(|o| o.abs() < 35.0).count() as f64 / (b.len() - 100 - late) as f64
            };
            let best = (0..10).map(good).fold(0.0, f64::max);
            assert!(best > 0.95, "{kind:?} at {hertz} Hz: {best} of the time in tune");
            assert!(a[100..].iter().chain(&b[100..]).all(|v| v.0), "a wave was lost");
        }
    }

    #[test]
    fn nothing_later_changes_what_came_out() {
        let x = speech(2.0, 120.0, 9);
        let mut z = x.clone();
        z[60_000..].iter_mut().for_each(|z| *z = 0.7);
        for kind in KINDS {
            assert_eq!(run(Some(kind), &x, 480)[..60_000], run(Some(kind), &z, 480)[..60_000], "{kind:?}");
        }
    }

    #[test]
    fn blocks_of_any_size_sound_the_same() {
        let x = speech(1.0, 170.0, 2);
        for kind in KINDS {
            let want = run(Some(kind), &x, 480);
            for block in [1, 128, 700] {
                assert!(run(Some(kind), &x, block) == want, "{kind:?} in blocks of {block}");
            }
        }
    }

    #[test]
    fn strange_sound_does_no_harm() {
        let mut noise = Noise(3);
        let mut sounds = vec![vec![0.0; 48_000], vec![1.0; 48_000], vec![f32::NAN; 48_000]];
        sounds.push((0..48_000).map(|_| noise.next() as f32).collect());
        sounds.push((0..48_000).map(|i| if i / 300 % 2 == 0 { 1.0 } else { -1.0 }).collect());
        sounds.push(vowel(48_000, A, |t| if (t * 20.0).fract() < 0.5 { 72.0 } else { 390.0 }));
        let edge = [(12.0, -8.0), (-12.0, 8.0), (f32::NAN, 99.0)].map(|(pitch, formant)| Kind::Custom { pitch, formant });
        for (n, mut x) in sounds.into_iter().enumerate() {
            x.extend([0.0; 48_000 * 4]);
            for kind in KINDS.into_iter().chain(edge) {
                let mut c = Changer::new();
                c.set(Some(Settings::new(kind)));
                let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
                y[48_000..].iter_mut().for_each(|y| *y = [0.0]);
                c.process(&mut y);
                let top = largest(y.as_flattened());
                assert!(
                    top.is_finite() && y.iter().all(|y| y[0].is_finite()) && top < 8.0,
                    "sound {n} with {kind:?}: {top}"
                );
                assert!(largest(y[48_000 * 4..].as_flattened()) < 1e-3, "sound {n} with {kind:?} never ends");
            }
        }
    }

    #[test]
    fn off_changes_nothing() {
        let x = speech(1.0, 120.0, 1);
        assert!(run(None, &x, 480) == x);
        let mut c = Changer::new();
        assert!(c.idle());
        c.set(Some(Settings::new(Kind::Kid)));
        assert!(!c.idle());
        let mut y = [[0.1]; 9600];
        c.process(&mut y);
        c.set(None);
        c.process(&mut y);
        assert!(c.idle());
        let mut y = [[0.1]; 480];
        c.process(&mut y);
        assert_eq!(y, [[0.1]; 480]);
    }

    /// The largest step from one sample to the next while voices change is not above that of the voices alone.
    #[test]
    fn switching_never_clicks() {
        let x = vowel(48_000 * 5, A, |t| 120.0 + 20.0 * (TAU * t).sin());
        let jump = |y: &[f32]| y.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        let most = KINDS.iter().map(|k| jump(&run(Some(*k), &x, 480)[4800..])).fold(jump(&x), f32::max);
        let mut c = Changer::new();
        let mut y: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
        for (n, y) in y.chunks_mut(480).enumerate() {
            // Also in the middle of a change
            let at = n / 7 % (KINDS.len() + 1);
            c.set(KINDS.get(at).map(|k| Settings::new(*k)));
            c.process(y);
        }
        assert!(jump(y.as_flattened()) <= most, "a jump of {}, {most} without", jump(y.as_flattened()));
    }

    #[test]
    fn noise_keeps_its_level() {
        let mut noise = Noise(7);
        let x: Vec<f32> = (0..96_000).map(|_| (noise.next() * 0.2) as f32).collect();
        for formant in [-8.0, -3.0, -1.0, 0.0, 1.0, 3.0, 8.0] {
            let y = run(Some(Kind::Custom { pitch: 3.0, formant }), &x, 480);
            let off = power(&y[24_000..]) - power(&x[24_000..]);
            assert!(off.abs() < 2.0, "{off} dB at {formant}");
        }
    }

    #[test]
    fn voices_are_as_loud_as_the_real_one() {
        for hertz in [110.0, 210.0] {
            let x = speech(10.0, hertz, 5);
            let level = |x: &[f32]| {
                let mut e = crate::polish::Ear::default();
                10.0 * x.iter().map(|x| e.step(*x).powi(2)).sum::<f64>().log10()
            };
            for kind in KINDS {
                let off = level(&run(Some(kind), &x, 480)) - level(&x);
                assert!(off.abs() < 2.5, "{kind:?} at {hertz} Hz: {off} dB");
            }
        }
    }

    #[test]
    fn robot_has_one_pitch_and_android_keeps_the_melody() {
        for hertz in [100.0, 180.0, 240.0] {
            let x = vowel(60_000, A, |t| hertz * (1.0 + 0.1 * t));
            let robot = pitch_of(&run(Some(Kind::Robot), &x, 480)[36_000..]);
            assert!((robot / 110.0 - 1.0).abs() < 0.01, "{robot} Hz from {hertz}");
        }
        assert!(!Recipe::new(&Settings::new(Kind::Android)).moves());
    }

    #[test]
    #[ignore = "prints numbers"]
    fn report() {
        for hertz in [100.0, 180.0, 240.0] {
            let x = vowel(72_000, A, |_| hertz);
            for kind in MOVED {
                let r = Recipe::new(&Settings::new(kind));
                let y = run(Some(kind), &x, 480);
                let want = vowel(72_000, A.map(|(f, w)| (f * r.formant, w * r.formant)), |_| hertz * r.pitch);
                println!(
                    "{hertz} {kind:?}: pitch {:.4}, formants {:?} for {:?}, {:.1} dB",
                    pitch_of(&y[24_000..]) / hertz / r.pitch,
                    formants_of(&y[24_000..48_000]),
                    formants_of(&want[24_000..48_000]),
                    power(&y[24_000..]) - power(&x[24_000..]),
                );
            }
        }
        for hertz in [80.0, 100.0, 180.0, 240.0] {
            let mut x = vec![0.0; 24_000];
            x.extend(vowel(24_000, A, |_| hertz));
            let mut t = Tracker::new();
            let found = x.iter().position(|x| t.push(*x, true) && t.voiced).expect("a voice");
            println!("{hertz} Hz: pitch known after {:.0} ms", (found as f64 - 24_000.0) / 48.0);
        }
        for hertz in [110.0, 210.0] {
            let x = speech(12.0, hertz, 5);
            let level = |x: &[f32]| {
                let mut e = crate::polish::Ear::default();
                10.0 * (x.iter().map(|x| e.step(*x).powi(2)).sum::<f64>() / x.len() as f64).log10()
            };
            println!("speech at {hertz} Hz, {:.1} dB, peak {}", level(&x), largest(&x));
            for kind in KINDS {
                let y = run(Some(kind), &x, 480);
                println!(
                    "{:10} level {:+.1} dB, peak {:.2}, {:.1} ms later",
                    kind.id(),
                    level(&y) - level(&x),
                    largest(&y),
                    late(&x, &y) / 48.0
                );
            }
        }
        let mut noise = Noise(7);
        let x: Vec<f32> = (0..96_000).map(|_| (noise.next() * 0.2) as f32).collect();
        for formant in [-8.0, -4.0, -2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0, 4.0, 8.0] {
            let y = run(Some(Kind::Custom { pitch: 3.0, formant }), &x, 480);
            let steps: Vec<f64> = y[24_000..].chunks(48).map(power).collect();
            let mean = steps.iter().sum::<f64>() / steps.len() as f64;
            let spread = (steps.iter().map(|s| (s - mean).powi(2)).sum::<f64>() / steps.len() as f64).sqrt();
            println!(
                "noise, formant {formant}: {:+.1} dB, spread {spread:.1}",
                power(&y[24_000..]) - power(&x[24_000..])
            );
        }
    }

    #[test]
    #[ignore = "prints times"]
    fn speed() {
        let x = speech(20.0, 130.0, 3);
        for kind in KINDS {
            let start = std::time::Instant::now();
            let y = run(Some(kind), &x, 480);
            println!(
                "{:10} {:.2} ms for a second of sound",
                kind.id(),
                start.elapsed().as_secs_f64() * 1000.0 / 20.0
            );
            assert!(y[0].is_finite());
        }
    }
}
