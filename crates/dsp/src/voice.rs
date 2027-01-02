//! The voice effects for the microphone and for incoming chat: noise reduction or AI noise cancelling, noise gate,
//! volume stabiliser. Gate and stabiliser look at nothing ahead, so only the first two make the sound later.
use crate::{
    changer::{self, Changer},
    clean::{self, Cleaner},
    db,
    eq::{Band, Equalizer, Kind, SECTIONS},
    polish::{self, soften, Leveller, Tamer},
    preset::{self, Preset},
    reduce::{self, Reducer},
    studio::{self, Studio},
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
        let mut remaining = input;
        while !remaining.is_empty() {
            let s = self.settings;
            let wanted = s.cleaning();
            // End the fade on a block boundary. Otherwise a reset loses part of the packet.
            let (hop, pending) = match (self.cleaning, &self.ai, &self.plain) {
                (Cleaning::Ai, Some(c), _) => (clean::HOP, c.pending()),
                (Cleaning::Plain, _, Some(c)) => (reduce::HOP, c.pending()),
                _ => (PART, 0),
            };
            if self.cleaning != wanted && self.fade == 0 && pending == 0 {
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
            let limit = if up { PART } else { hop - pending };
            let (input, tail) = remaining.split_at(remaining.len().min(limit));
            remaining = tail;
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
    /// Another voice, `None` for the real one
    pub changer: Option<changer::Settings>,
    pub polish: polish::Settings,
    /// What was found for this voice, on top of the preset
    pub studio: Option<Studio>,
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
            changer: None,
            polish: polish::Settings::OFF,
            studio: None,
        }
    }
}

pub struct Mic {
    voice: Voice<1>,
    /// Gain of the studio equaliser, and its goal
    raise: [f32; 2],
    leveller: Leveller,
    eq: Equalizer<1>,
    studio: Equalizer<1>,
    tamer: Tamer,
    polish: polish::Settings,
    changer: Changer,
    gain: [f32; 2],
    /// Gain that keeps peaks in range. A real limiter would have to look ahead, and that is delay.
    hold: f32,
    /// Samples until `hold` may go back up
    wait: usize,
}

/// Peaks are held here, and `soften` bends what is left of them to below 0.98.
const CEILING: f32 = 1.0;
/// Samples that the gain stays after a peak close to the ceiling, 25 ms: longer than one wave of the lowest voice. Going back
/// up between the waves would cut the top off the next one.
const HOLD_PEAK: usize = 1200;

/// Moves a gain to its goal in about 5 ms.
#[inline(always)]
fn glide([gain, goal]: &mut [f32; 2]) -> f32 {
    if *gain != *goal {
        *gain += (*goal - *gain) * 0.004;
        if (*gain - *goal).abs() < 1e-4 * *goal {
            *gain = *goal;
        }
    }
    *gain
}

/// Bands that are off where there is nothing to do. No list that grows: this runs on the audio thread.
fn studio_bands(plan: &Plan) -> [Band; studio::BANDS + 1] {
    let nothing = Band {
        enabled: false,
        q: 1.0,
        frequency: 1000.0,
        gain: 0.0,
        kind: Kind::Peak,
    };
    plan.studio.map_or([nothing; studio::BANDS + 1], |s| s.bands())
}

impl Mic {
    pub fn new(plan: &Plan) -> Self {
        let mut changer = Changer::new();
        changer.set(plan.changer);
        Self {
            voice: Voice::new(&plan.settings),
            raise: [studio::gain(&plan.studio); 2],
            leveller: Leveller::default(),
            eq: Equalizer::new(&plan.bands, RATE as f64),
            studio: Equalizer::new(&studio_bands(plan), RATE as f64),
            tamer: Tamer::new(),
            polish: plan.polish,
            changer,
            gain: [plan.gain; 2],
            hold: 1.0,
            wait: 0,
        }
    }

    pub fn set(&mut self, plan: &Plan) {
        self.voice.set(&plan.settings);
        self.raise[1] = studio::gain(&plan.studio);
        self.eq.set(&plan.bands);
        self.studio.set(&studio_bands(plan));
        self.polish = plan.polish;
        self.changer.set(plan.changer);
        self.gain[1] = plan.gain;
    }

    /// The old cleaner can still run during a fade to another preset.
    pub fn uses_ai(&self) -> bool {
        self.voice.cleaning == Cleaning::Ai || self.voice.settings.clean.is_some()
    }

    /// True when sound passes unchanged, but for peaks.
    pub fn idle(&self) -> bool {
        self.voice.idle()
            && self.leveller.idle(self.polish.level)
            && self.eq.idle()
            && self.studio.idle()
            && self.tamer.idle(self.polish)
            && self.changer.idle()
            && [self.raise, self.gain] == [[1.0; 2]; 2]
            && self.hold == 1.0
    }

    pub fn process(&mut self, input: &[[f32; 1]], mut out: impl FnMut(&[[f32; 1]])) {
        let Self {
            voice,
            raise,
            leveller,
            eq,
            studio,
            tamer,
            polish,
            changer,
            gain,
            hold,
            wait,
        } = self;
        let mut buffer = [[0.0; 1]; PART];
        voice.process(input, |x| {
            let y = &mut buffer[..x.len()];
            y.copy_from_slice(x);
            if *raise != [1.0; 2] {
                y.iter_mut().for_each(|y| y[0] *= glide(raise));
            }
            leveller.process(y, polish.level);
            eq.process(y);
            if !studio.idle() {
                studio.process(y);
            }
            tamer.process(y, *polish);
            changer.process(y);
            for y in y.iter_mut() {
                let v = y[0] * glide(gain);
                if *wait > 0 {
                    *wait -= 1;
                } else {
                    *hold += (1.0 - *hold) * 0.0004; // back in 50 ms
                }
                let top = v.abs() * *hold;
                if top > CEILING {
                    *hold = CEILING / v.abs();
                }
                if top > 0.9 * CEILING {
                    *wait = HOLD_PEAK;
                }
                if *hold > 0.9999 {
                    *hold = 1.0;
                }
                y[0] = soften(v * *hold);
            }
            out(y);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changer::tests::{largest, speech, Noise};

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
    fn switching_cleaners_keeps_every_frame() {
        for settings in [
            Settings {
                steady: 0.5,
                ..Settings::OFF
            },
            Settings {
                clean: Some(0.004),
                ..Settings::OFF
            },
        ] {
            let mut voice = Voice::<1>::new(&settings);
            let mut frames = 0;
            for i in 0..6 {
                if i == 1 {
                    voice.set(&Settings::OFF);
                }
                voice.process(&[[0.0]; 144], |x| frames += x.len());
            }
            assert_eq!(frames, 6 * 144);
        }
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
            changer: None,
            polish: polish::Settings::OFF,
            studio: None,
        };
        let mut m = Mic::new(&plan);
        m.process(&tone(0.9, 4800), |y| assert!(peak(y) <= 0.98));
    }

    fn plain() -> Plan {
        Plan {
            settings: Settings::OFF,
            bands: crate::chain::Plan::default().bands,
            gain: 1.0,
            echo: false,
            changer: None,
            polish: polish::Settings::OFF,
            studio: None,
        }
    }

    /// Everything at once
    fn full(kind: changer::Kind) -> Plan {
        let peak = |hz, db| studio::Peak { hz, db, q: 1.0 };
        Plan {
            changer: Some(changer::Settings::new(kind)),
            polish: polish::Settings {
                sharp: true,
                plosive: true,
                level: true,
            },
            studio: Some(Studio {
                bands: [
                    peak(200.0, -4.0),
                    peak(500.0, 2.0),
                    peak(1500.0, -2.0),
                    peak(3000.0, 4.0),
                    peak(9000.0, 2.0),
                ],
                highpass: 80.0,
                gain: 9.0,
            }),
            ..plain()
        }
    }

    fn through(m: &mut Mic, x: &[f32], block: usize) -> Vec<f32> {
        let mut y = vec![];
        for x in x.chunks(block) {
            let x: Vec<[f32; 1]> = x.iter().map(|x| [*x]).collect();
            m.process(&x, |b| y.extend_from_slice(b.as_flattened()));
        }
        y
    }

    #[test]
    fn a_plain_plan_changes_nothing() {
        let x: Vec<f32> = speech(3.0, 120.0, 1).iter().map(|x| x * 0.69 / 0.7).collect();
        assert!(largest(&x) < 0.7);
        let mut m = Mic::new(&plain());
        assert!(m.idle());
        assert_eq!(through(&mut m, &x, 480), x);
        assert!(m.idle());
        // And again after everything was on
        m.set(&full(changer::Kind::Demon));
        assert!(!m.idle());
        through(&mut m, &x, 480);
        m.set(&plain());
        through(&mut m, &[0.1; 96_000], 480);
        assert!(m.idle());
        assert_eq!(through(&mut m, &x, 480), x);
    }

    #[test]
    fn nothing_gets_past_the_limit() {
        let mut noise = Noise(3);
        let mut sounds = vec![vec![0.0; 48_000], vec![1.0; 48_000], speech(3.0, 200.0, 2)];
        sounds.push((0..48_000).map(|_| noise.next() as f32).collect());
        for (i, x) in sounds.iter().enumerate() {
            for (id, _) in changer::ALL {
                let mut plan = full(changer::Kind::from_id(id).unwrap());
                plan.gain = 4.0;
                let y = through(&mut Mic::new(&plan), x, 480);
                assert!(
                    y.iter().all(|y| y.is_finite()) && largest(&y) <= 0.98,
                    "{id} with sound {i}: {}",
                    largest(&y)
                );
            }
        }
    }

    #[test]
    fn microphone_sounds_the_same_in_blocks_of_any_size() {
        let x = speech(1.0, 170.0, 2);
        let want = through(&mut Mic::new(&full(changer::Kind::Alien)), &x, 480);
        for block in [1, 128, 700] {
            assert!(
                through(&mut Mic::new(&full(changer::Kind::Alien)), &x, block) == want,
                "blocks of {block}"
            );
        }
    }

    /// Distortion in dB of a tone with waves of `wave` samples that is `over` times full scale, from second to tenth harmonic
    fn distortion(over: f32, wave: usize) -> f64 {
        let x: Vec<f32> = (0..48_000)
            .map(|i| over * (std::f32::consts::TAU * i as f32 / wave as f32).sin())
            .collect();
        let y = through(&mut Mic::new(&plain()), &x, 480);
        let part = |n: usize| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, y) in y[24_000..].iter().enumerate() {
                let (sin, cos) = (std::f64::consts::TAU * (i * n % wave) as f64 / wave as f64).sin_cos();
                re += *y as f64 * cos;
                im += *y as f64 * sin;
            }
            re * re + im * im
        };
        10.0 * ((2..=10).map(part).sum::<f64>() / part(1)).log10()
    }

    #[test]
    fn loud_voices_bend_and_do_not_break() {
        for over in [0.9, 1.0, 2.0, 4.0] {
            println!("{over} times full scale: {:.1} dB", distortion(over, 240));
            assert!(distortion(over, 240) < -24.0, "{over}: {}", distortion(over, 240));
        }
    }

    /// A deep voice at 80 Hz, too loud by 6 or 12 dB: the limiter keeps its gain from one wave to the next, and does not cut
    /// the top off each.
    #[test]
    fn loud_deep_voices_are_not_cut_at_every_wave() {
        for over in [2.0, 4.0] {
            let d = distortion(over, 600);
            println!("{over} times full scale at 80 Hz: {d:.1} dB");
            assert!(d < -28.0, "{over}: {d} dB");
        }
    }

    #[test]
    #[ignore = "prints times"]
    fn speed() {
        let x = speech(20.0, 130.0, 3);
        let time = |what: &str, plan: &Plan| {
            let start = std::time::Instant::now();
            through(&mut Mic::new(plan), &x, 480);
            println!("{what:10} {:.2} ms for a second of sound", start.elapsed().as_secs_f64() * 1000.0 / 20.0);
        };
        time("nothing", &plain());
        time(
            "polish",
            &Plan {
                polish: full(changer::Kind::Kid).polish,
                ..plain()
            },
        );
        time(
            "studio",
            &Plan {
                studio: full(changer::Kind::Kid).studio,
                ..plain()
            },
        );
        time("everything", &full(changer::Kind::Alien));
    }
}
