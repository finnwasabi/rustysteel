//! The voice effects for the microphone and for incoming chat: noise reduction or AI noise cancelling, noise gate,
//! volume stabiliser. Gate and stabiliser look at nothing ahead, so only the first two make the sound later.
use crate::{
    clean::{self, Cleaner},
    db,
    eq::{Band, Equalizer, SECTIONS},
    preset::{self, Preset},
    reduce::{self, Reducer},
};

const RATE: f32 = 48_000.0;
/// Samples for the short pause around a change that moves the sound in time
const FADE: usize = 240;
/// Frames of sound worked on at once
const PART: usize = 480;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gate {
    Off,
    /// Threshold in dB below full scale
    At(f32),
    /// Follows the noise in the room
    Auto,
}

/// What a voice preset asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// AI noise cancelling: the share of the original that stays, as a gain
    pub clean: Option<f32>,
    /// Steady noise and knocks, from 0 to 1. Not used together with the AI, which does both better.
    pub steady: f32,
    pub knock: f32,
    pub gate: Gate,
    pub stabilise: f32,
}

impl Settings {
    pub const OFF: Self = Self {
        clean: None,
        steady: 0.0,
        knock: 0.0,
        gate: Gate::Off,
        stabilise: 0.0,
    };

    pub fn new(p: &preset::Voice) -> Self {
        if !p.global_enable_state {
            return Self::OFF;
        }
        let amount = |a: preset::Amount| if a.enabled { a.value.clamp(0.0, 1.0) as f32 } else { 0.0 };
        let ai = p.noise_canceling_state;
        if ai.enabled {
            clean::warm(); // here and not on the audio thread
        }
        Self {
            // Sonar's value is in units of 60 dB.
            clean: ai.enabled.then(|| db(-60.0 * ai.value.clamp(0.0, 1.0)) as f32),
            steady: amount(p.noise_reduction_state),
            knock: amount(p.impact_noise_reduction_state),
            gate: match (p.noise_gate_state.enabled, p.automatic_noise_gate_state.enabled) {
                (false, _) => Gate::Off,
                (true, true) => Gate::Auto,
                (true, false) => Gate::At(p.noise_gate_state.value as f32),
            },
            stabilise: amount(p.volume_stabilizer_state),
        }
    }

    fn cleaning(&self) -> Cleaning {
        match self.clean {
            Some(_) => Cleaning::Ai,
            None if self.steady > 0.0 || self.knock > 0.0 => Cleaning::Plain,
            None => Cleaning::Off,
        }
    }

    /// How much later the sound comes out than the end of the block it came in with, in frames
    pub fn late(&self) -> usize {
        match self.cleaning() {
            Cleaning::Ai => clean::LATE,
            Cleaning::Plain => reduce::LATE,
            Cleaning::Off => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cleaning {
    Off,
    Plain,
    Ai,
}

/// Sound goes in and comes out in amounts that differ: the parts that clean work in blocks. Nothing is held back for
/// longer than needed, so whoever plays the sound decides how much to queue.
pub struct Voice<const N: usize> {
    settings: Settings,
    cleaning: Cleaning,
    /// From 0 to `FADE`, for the change between two ways of cleaning
    fade: usize,
    /// Samples of silence before it goes up: the new way has no sound yet
    wait: usize,
    ai: Option<Box<Cleaner<N>>>,
    plain: Option<Box<Reducer<N>>>,
    gate: Gater<N>,
    stabiliser: Stabiliser<N>,
}

impl<const N: usize> Voice<N> {
    pub fn new(settings: &Settings) -> Self {
        let mut v = Self {
            settings: *settings,
            cleaning: settings.cleaning(),
            fade: FADE,
            wait: 0,
            ai: None,
            plain: None,
            gate: Gater::default(),
            stabiliser: Stabiliser::default(),
        };
        v.set(settings);
        v
    }

    /// Turning a way of cleaning on for the first time allocates, later changes do not.
    pub fn set(&mut self, settings: &Settings) {
        self.settings = *settings;
        match settings.cleaning() {
            Cleaning::Ai => _ = self.ai.get_or_insert_default(),
            Cleaning::Plain => _ = self.plain.get_or_insert_default(),
            Cleaning::Off => {}
        }
    }

    /// True when sound passes unchanged.
    pub fn idle(&self) -> bool {
        self.settings == Settings::OFF && self.cleaning == Cleaning::Off && self.fade == FADE && self.gate.open() && self.stabiliser.done()
    }

    /// Calls `out` with sound as it gets ready.
    pub fn process(&mut self, input: &[[f32; N]], mut out: impl FnMut(&[[f32; N]])) {
        let mut buffer = [[0.0; N]; PART];
        for input in input.chunks(PART) {
            let s = self.settings;
            let wanted = s.cleaning();
            if self.cleaning != wanted && self.fade == 0 {
                self.cleaning = wanted;
                self.wait = s.late();
                match wanted {
                    Cleaning::Ai => self.ai.as_mut().map_or((), |c| c.reset()),
                    Cleaning::Plain => self.plain.as_mut().map_or((), |c| c.reset()),
                    Cleaning::Off => {}
                }
            }
            let (gate, stabiliser) = (&mut self.gate, &mut self.stabiliser);
            let (fade, wait) = (&mut self.fade, &mut self.wait);
            let up = self.cleaning == wanted;
            let mut rest = |x: &[[f32; N]]| {
                let y = &mut buffer[..x.len()];
                y.copy_from_slice(x);
                gate.process(y, s.gate);
                stabiliser.process(y, s.stabilise);
                if !(up && *fade == FADE) {
                    for y in y.iter_mut() {
                        match up {
                            true if *wait > 0 => *wait -= 1,
                            true => *fade = (*fade + 1).min(FADE),
                            false => *fade = fade.saturating_sub(1),
                        }
                        *y = y.map(|v| v * *fade as f32 / FADE as f32);
                    }
                }
                out(y);
            };
            match (self.cleaning, &mut self.ai, &mut self.plain) {
                (Cleaning::Ai, Some(c), _) => c.process(input, s.clean.unwrap_or(1.0), |b| rest(b)),
                (Cleaning::Plain, _, Some(c)) => c.process(input, s.steady, s.knock, |b| rest(b)),
                _ => rest(input),
            }
        }
    }
}

/// Level of the loudest channel without the bass, where hum and bumps are
struct Follower<const N: usize> {
    low: [f32; N],
}

impl<const N: usize> Default for Follower<N> {
    fn default() -> Self {
        Self { low: [0.0; N] }
    }
}

impl<const N: usize> Follower<N> {
    fn step(&mut self, x: &[f32; N]) -> f32 {
        let mut top = 0f32;
        for (x, low) in x.iter().zip(&mut self.low) {
            *low += (x - *low) * 0.0157; // one pole at 120 Hz
            top = top.max((x - *low).abs());
        }
        top
    }
}

/// Turns the sound off while nobody talks.
struct Gater<const N: usize> {
    follower: Follower<N>,
    level: f32,
    gain: f32,
    /// Samples until it may close
    hold: usize,
    /// Quietest level of the last seconds, for the automatic threshold
    least: [f32; 8],
    now: f32,
    count: usize,
}

/// The gate opens in 1 ms, stays open for 200 ms after the last word and closes in about 100 ms.
const HOLD: usize = 9600;
/// How far under its threshold the gate closes, as a gain (4 dB)
const CLOSE: f32 = 0.63;
/// The automatic threshold is this much above the noise (12 dB), but never outside -60 to -26 dB.
const ABOVE: f32 = 4.0;
const LOWEST: f32 = 0.001;
const HIGHEST: f32 = 0.05;

impl<const N: usize> Default for Gater<N> {
    fn default() -> Self {
        Self {
            follower: Follower::default(),
            level: 0.0,
            gain: 1.0,
            hold: HOLD,
            least: [f32::MAX; 8],
            now: f32::MAX,
            count: 0,
        }
    }
}

impl<const N: usize> Gater<N> {
    fn open(&self) -> bool {
        self.gain == 1.0
    }

    fn process(&mut self, sound: &mut [[f32; N]], gate: Gate) {
        if gate == Gate::Off && self.open() {
            return;
        }
        let threshold = match gate {
            Gate::Off => 0.0,
            Gate::At(t) => db(t as f64) as f32,
            Gate::Auto => {
                let least = self.least.iter().fold(self.now, |a, b| a.min(*b));
                if least == f32::MAX {
                    LOWEST
                } else {
                    (least * ABOVE).clamp(LOWEST, HIGHEST)
                }
            }
        };
        for x in sound {
            let top = self.follower.step(x);
            // Peaks, falling back within 15 ms
            self.level = if top > self.level { top } else { self.level * 0.9986 };
            self.count += 1;
            if self.count.is_multiple_of(1024) {
                self.now = self.now.min(self.level);
                if self.count == 24 * 1024 {
                    self.count = 0;
                    self.least.rotate_left(1);
                    self.least[7] = self.now;
                    self.now = f32::MAX;
                }
            }
            if self.level >= threshold {
                self.hold = HOLD;
            } else if self.level < threshold * CLOSE {
                self.hold = self.hold.saturating_sub(1);
            }
            self.gain = if self.hold > 0 {
                (self.gain + 1.0 / 48.0).min(1.0)
            } else if self.gain > 1e-4 {
                self.gain * 0.9985
            } else {
                0.0
            };
            *x = x.map(|v| v * self.gain);
        }
    }
}

/// Brings a voice that goes up and down in level closer to one level, `USUAL`.
struct Stabiliser<const N: usize> {
    follower: Follower<N>,
    square: f32,
    /// dB, and its goal
    gain: f32,
    goal: f32,
    linear: f32,
    count: usize,
}

/// Level in dB that stays as it is: a normal voice close to a microphone
const USUAL: f32 = -20.0;

impl<const N: usize> Default for Stabiliser<N> {
    fn default() -> Self {
        Self {
            follower: Follower::default(),
            square: 0.0,
            gain: 0.0,
            goal: 0.0,
            linear: 1.0,
            count: 0,
        }
    }
}

impl<const N: usize> Stabiliser<N> {
    /// Faded back to no change
    fn done(&self) -> bool {
        self.gain == 0.0 && self.linear == 1.0
    }

    fn process(&mut self, sound: &mut [[f32; N]], amount: f32) {
        if amount == 0.0 && self.gain.abs() < 0.01 {
            self.gain = 0.0;
            self.linear = 1.0;
            return;
        }
        for x in sound {
            let top = self.follower.step(x);
            let square = top * top * 0.5;
            // Up in 5 ms, down in 150 ms
            let speed = if square > self.square {
                1.0 / (0.005 * RATE)
            } else {
                1.0 / (0.15 * RATE)
            };
            self.square += (square - self.square) * speed;
            if self.count == 0 {
                self.count = 16;
                self.goal = curve(10.0 * (self.square + 1e-12).log10(), amount);
                let speed = if self.goal < self.gain {
                    16.0 / (0.004 * RATE)
                } else {
                    16.0 / (0.08 * RATE)
                };
                self.gain += (self.goal - self.gain) * speed;
            }
            self.count -= 1;
            // Straight steps of 16 samples would be heard on a pure tone, this follows them smoothly.
            if self.count.is_multiple_of(4) {
                self.linear += (db(self.gain as f64) as f32 - self.linear) * 0.25;
            }
            *x = x.map(|v| v * self.linear);
        }
    }
}

/// Gain in dB for a voice at `level`. Up to 30 dB below the usual level things get louder, below that less and less,
/// so that a silent room is not turned up.
fn curve(level: f32, amount: f32) -> f32 {
    let slope = 0.85 * amount;
    let off = USUAL - level;
    let most = 24.0 * amount;
    if off <= 30.0 {
        (off * slope).min(most)
    } else {
        (30.0 * slope).min(most) * (1.0 - (off - 30.0) / 20.0).max(0.0)
    }
}

/// Everything that happens to the microphone.
#[derive(Clone)]
pub struct Plan {
    pub settings: Settings,
    pub bands: [Band; SECTIONS],
    /// Linear
    pub gain: f32,
    /// Take out what the speakers play. Not done here: Windows does that where it reads the microphone.
    pub echo: bool,
}

impl Plan {
    /// Sonar's presets for the microphone are voice presets. Others only give their equaliser.
    pub fn new(preset: &Preset, volume: f32) -> Self {
        let plan = crate::chain::Plan::new(preset, None, 1.0);
        Self {
            settings: plan.voice,
            bands: plan.bands,
            gain: volume,
            echo: matches!(preset, Preset::Voice(p) if p.global_enable_state && p.acoustic_echo_canceling_state),
        }
    }
}

pub struct Mic {
    voice: Voice<1>,
    eq: Equalizer<1>,
    gain: f32,
    target: f32,
    /// Gain that keeps peaks in range. A real limiter would have to look ahead, and that is delay.
    hold: f32,
}

const CEILING: f32 = 0.98;

impl Mic {
    pub fn new(plan: &Plan) -> Self {
        Self {
            voice: Voice::new(&plan.settings),
            eq: Equalizer::new(&plan.bands, RATE as f64),
            gain: plan.gain,
            target: plan.gain,
            hold: 1.0,
        }
    }

    pub fn set(&mut self, plan: &Plan) {
        self.voice.set(&plan.settings);
        self.eq.set(&plan.bands);
        self.target = plan.gain;
    }

    pub fn process(&mut self, input: &[[f32; 1]], mut out: impl FnMut(&[[f32; 1]])) {
        let (eq, gain, hold) = (&mut self.eq, &mut self.gain, &mut self.hold);
        let mut buffer = [[0.0; 1]; PART];
        self.voice.process(input, |x| {
            let y = &mut buffer[..x.len()];
            y.copy_from_slice(x);
            eq.process(y);
            for y in y.iter_mut() {
                if *gain != self.target {
                    *gain += (self.target - *gain) * 0.004; // about 5 ms
                    if (*gain - self.target).abs() < 1e-6 {
                        *gain = self.target;
                    }
                }
                let v = y[0] * *gain;
                *hold += (1.0 - *hold) * 0.0004; // back in 50 ms
                if v.abs() * *hold > CEILING {
                    *hold = CEILING / v.abs();
                }
                if *hold > 0.9999 {
                    *hold = 1.0;
                }
                y[0] = v * *hold;
            }
            out(y);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: Settings, x: &[[f32; 1]]) -> Vec<[f32; 1]> {
        let mut v = Voice::<1>::new(&s);
        let mut y = vec![];
        for x in x.chunks(700) {
            v.process(x, |b| y.extend_from_slice(b));
        }
        y
    }

    fn tone(level: f32, n: usize) -> Vec<[f32; 1]> {
        (0..n).map(|i| [(i as f32 * 0.13).sin() * level]).collect()
    }

    fn peak(x: &[[f32; 1]]) -> f32 {
        x.iter().fold(0.0, |m, v| m.max(v[0].abs()))
    }

    #[test]
    fn off_changes_nothing_and_costs_no_time() {
        let x = tone(0.3, 9600);
        assert_eq!(run(Settings::OFF, &x), x);
        assert_eq!(Settings::OFF.late(), 0);
    }

    #[test]
    fn gate_closes_below_its_threshold_only() {
        let gate = Settings {
            gate: Gate::At(-40.0),
            ..Settings::OFF
        };
        let mut x = tone(0.005, 48_000);
        x.extend(tone(0.02, 48_000));
        let y = run(gate, &x);
        assert_eq!(peak(&y[43_200..48_000]), 0.0);
        // The first word is not cut off: open after 2 ms
        assert_eq!(y[48_096..], x[48_096..]);
    }

    #[test]
    fn automatic_gate_finds_the_noise() {
        let auto = Settings {
            gate: Gate::Auto,
            ..Settings::OFF
        };
        for level in [0.001, 0.008] {
            let mut x = tone(level, 48_000 * 6);
            x.extend(tone(level * 8.0, 48_000));
            let y = run(auto, &x);
            assert!(peak(&y[48_000 * 5..48_000 * 6]) < level * 0.01, "noise of {level} comes through");
            assert!(peak(&y[48_000 * 6 + 4800..]) > level * 7.9);
        }
    }

    #[test]
    fn stabiliser_brings_levels_together() {
        let level = |amount, x: f32| {
            let s = Settings {
                stabilise: amount,
                ..Settings::OFF
            };
            20.0 * (peak(&run(s, &tone(x, 48_000))[24_000..]) / 0.1414).log10()
        };
        // 24 dB between the two
        let spread = level(1.0, 0.5) - level(1.0, 0.0315);
        assert!((3.0..9.0).contains(&spread), "{spread} dB left");
        let half = level(0.5, 0.5) - level(0.5, 0.0315);
        assert!((12.0..18.0).contains(&half), "{half} dB left");
        assert!(level(1.0, 0.1414).abs() < 2.0, "a normal voice stays: {}", level(1.0, 0.1414));
        assert!(level(1.0, 0.0001) < -58.0, "silence is not turned up");
    }

    #[test]
    fn switching_never_clicks() {
        let x = tone(0.3, 96_000);
        let ai = Settings {
            clean: Some(1.0),
            ..Settings::OFF
        };
        let plain = Settings {
            knock: 0.01,
            ..Settings::OFF
        };
        let mut v = Voice::<1>::new(&Settings::OFF);
        let mut y = vec![];
        for (i, x) in x.chunks(480).enumerate() {
            v.set(&[Settings::OFF, ai, Settings::OFF, plain][i / 50]);
            v.process(x, |b| y.extend_from_slice(b));
        }
        let step = y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        assert!(step < 0.3 * 0.13 * 1.1, "a jump of {step}");
    }

    /// A channel leaves out the voice effects while they do nothing.
    #[test]
    fn stabiliser_comes_and_goes_without_a_click() {
        use crate::chain::{Chain, Plan};
        let on = Plan {
            voice: Settings {
                stabilise: 1.0,
                ..Settings::OFF
            },
            ..Plan::default()
        };
        for level in [0.02, 0.5] {
            let mut c = Chain::new(&Plan::default(), 480);
            let mut out = vec![];
            for (n, x) in tone(level, 48_000 * 4 + 240).chunks(480).enumerate() {
                match n {
                    100 | 300 => c.set(&on),
                    200 => c.set(&Plan::default()),
                    _ => {}
                }
                let x: Vec<_> = x.iter().map(|v| [v[0], v[0], 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]).collect();
                let mut y = vec![[0.0; 2]; x.len()];
                c.process(&x, &mut y);
                out.extend(y);
            }
            let top = out.iter().fold(0f32, |m, v| m.max(v[0].abs()));
            let step = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
            assert!(step < top * 0.13 * 1.1, "{level}: a jump of {step}, the tone goes up to {top}");
        }
        let mut v = Voice::<1>::new(&on.voice);
        v.process(&tone(0.02, 48_000), |_| {});
        v.set(&Settings::OFF);
        assert!(!v.idle());
        v.process(&tone(0.02, 96_000), |_| {});
        assert!(v.idle());
    }

    #[test]
    fn microphone_never_clips() {
        let plan = Plan {
            settings: Settings::OFF,
            bands: crate::chain::Plan::default().bands,
            gain: 4.0,
            echo: false,
        };
        let mut m = Mic::new(&plan);
        m.process(&tone(0.9, 4800), |y| assert!(peak(y) <= CEILING * 1.0001));
    }
}
