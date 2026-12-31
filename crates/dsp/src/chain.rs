//! What happens to the sound of one channel: surround or a plain downmix, then the equaliser, then the volume.
use crate::{
    db,
    eq::{Band, Equalizer, Kind, BANDS, SECTIONS},
    level::{Leveler, Target},
    preset::{Listening, Preset},
    surround::{Filters, Settings, Surround, CHANNELS},
    voice::{self, Voice},
};
use std::{collections::VecDeque, sync::Arc};

const RATE: f64 = 48_000.0;
/// Frames to fade between surround and the downmix.
const FADE: f32 = 1024.0;
/// Seconds for a volume change to get most of the way.
const GAIN: f64 = 0.005;

/// Everything a preset asks for, ready for the audio thread.
#[derive(Clone)]
pub struct Plan {
    pub surround: Option<Arc<Filters>>,
    pub bands: [Band; SECTIONS],
    /// Linear
    pub gain: f64,
    /// Smart volume
    pub loudness: Option<Target>,
    /// Effects for incoming chat
    pub voice: voice::Settings,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            surround: None,
            bands: [OFF; SECTIONS],
            gain: 1.0,
            loudness: None,
            voice: voice::Settings::OFF,
        }
    }
}

const OFF: Band = Band {
    enabled: false,
    q: std::f64::consts::FRAC_1_SQRT_2,
    frequency: 1000.0,
    gain: 0.0,
    kind: Kind::Peak,
};

/// The bass, voice and treble sliders. Bass follows Sonar, measured with its slider at 5.3: 3.05 dB around 108 Hz.
/// Voice and treble are our own shapes until they are measured too.
fn sliders(p: &Listening) -> [Band; SECTIONS - BANDS] {
    [
        (p.bass_boost_state, Kind::Peak, 108.0, 1.37, 3.05 / 5.3),
        (p.voice_clarity_state, Kind::Peak, 2500.0, OFF.q, 1.0),
        (p.treble_boost_state, Kind::HighShelf, 6000.0, OFF.q, 1.0),
    ]
    .map(|(a, kind, frequency, q, scale)| Band {
        enabled: a.enabled,
        gain: a.value * scale,
        frequency,
        q,
        kind,
    })
}

/// Surround settings of a preset, or `None` when it has surround off.
pub fn surround_settings(preset: &Preset, base: &Settings) -> Option<Settings> {
    match preset {
        Preset::Listening(p) if p.global_enable_state && p.virtual_surround_state => Some(Settings {
            room: Some(p.reverb_gain),
            speakers: p.form_factor == "speakers",
            ..base.clone().with_speakers(&p.virtual_surround_channels)
        }),
        _ => None,
    }
}

impl Plan {
    /// `volume` is linear and comes on top of the gain in the preset.
    pub fn new(preset: &Preset, surround: Option<Arc<Filters>>, volume: f64) -> Self {
        let mut plan = Self {
            surround,
            gain: volume,
            ..Self::default()
        };
        let (on, eq) = match preset {
            Preset::Listening(p) => (p.global_enable_state, &p.equalizer),
            Preset::Voice(p) => (p.global_enable_state, &p.equalizer),
        };
        if on && eq.enabled {
            plan.bands[..BANDS].copy_from_slice(&eq.bands());
        }
        if let Preset::Voice(p) = preset {
            plan.voice = voice::Settings::new(p);
        }
        if let (true, Preset::Listening(p)) = (on, preset) {
            // They belong to the equaliser, and its switch turns them off too.
            if eq.enabled {
                plan.bands[BANDS..].copy_from_slice(&sliders(p));
            }
            plan.gain *= db(p.general_gain);
            let s = &p.smart_volume;
            let level = match s.loudness.as_str() {
                "quiet" => -28.0,
                "loud" => -18.0,
                _ => -23.0,
            };
            plan.loudness = s.enabled.then_some(Target {
                level,
                // Sonar only says that the slider sets the impact. Here it starts at half the way.
                amount: 0.5 + s.volume_level.clamp(0.0, 1.0) / 2.0,
            });
        }
        plan
    }
}

/// At most one millisecond of amplitude smoothing when a block-based voice
/// cleaner changes delay. No extra buffered frames or heap storage.
const VOICE_EDGE: usize = 48;

#[derive(Default)]
struct VoiceBridge {
    last: [f32; 2],
    edge_from: [f32; 2],
    edge_left: usize,
    handoff_total: usize,
    handoff_left: usize,
    handoff_old: [f32; 2],
}

impl VoiceBridge {
    fn idle(&self) -> bool {
        self.edge_left == 0 && self.handoff_left == 0
    }

    fn edge(&mut self, from: [f32; 2]) {
        self.edge_from = from;
        self.edge_left = VOICE_EDGE;
    }

    // Keep the boundary continuous, even if an irregular packet leaves only
    // one missing frame. A small gap holds the last sample until the fade-in;
    // a longer gap fades it to zero rather than jumping into silence.
    fn gap(&mut self, missing: &mut [[f32; 2]]) {
        if missing.is_empty() {
            return;
        }
        let start = self.last;
        if missing.len() >= VOICE_EDGE {
            for (i, x) in missing.iter_mut().enumerate() {
                let gain = 1.0 - ((i + 1).min(VOICE_EDGE) as f32 / VOICE_EDGE as f32);
                *x = start.map(|v| v * gain);
            }
        } else {
            missing.fill(start);
        }
        self.edge(*missing.last().expect("nonempty"));
    }

    fn smooth(&mut self, frames: &mut [[f32; 2]]) {
        let n = frames.len().min(self.edge_left);
        for x in &mut frames[..n] {
            let t = (VOICE_EDGE - self.edge_left + 1) as f32 / VOICE_EDGE as f32;
            *x = std::array::from_fn(|i| self.edge_from[i] + (x[i] - self.edge_from[i]) * t);
            self.edge_left -= 1;
        }
    }

    // The remaining delayed frames cannot be played in series with live
    // samples without adding delay. Fade them into the live stream instead of
    // dropping them at full level. Maintain progress across short buffers.
    fn handoff(&mut self, queued: &mut VecDeque<[f32; 2]>, frames: &mut [[f32; 2]]) {
        if self.handoff_left == 0 && !queued.is_empty() {
            self.handoff_total = queued.len().max(VOICE_EDGE);
            self.handoff_left = self.handoff_total;
            self.handoff_old = self.last;
        }
        let n = frames.len().min(self.handoff_left);
        for x in &mut frames[..n] {
            if let Some(old) = queued.pop_front() {
                self.handoff_old = old;
            }
            let t = (self.handoff_total - self.handoff_left + 1) as f32 / self.handoff_total as f32;
            *x = std::array::from_fn(|i| self.handoff_old[i] + (x[i] - self.handoff_old[i]) * t);
            self.handoff_left -= 1;
        }
    }
}

pub struct Chain {
    surround: Option<Surround>,
    /// 0 is the downmix, 1 is surround
    wet: f32,
    wanted: f32,
    eq: Equalizer<2>,
    leveler: Leveler,
    loudness: Option<Target>,
    voice: Voice<2>,
    /// Sound that came out of `voice` and was not passed on yet
    spoken: VecDeque<[f32; 2]>,
    voice_bridge: VoiceBridge,
    /// Volume in dB that Windows applied before the sound came here
    pub slider: f64,
    gain: f64,
    target: f64,
    work: Vec<[f32; 2]>,
}

impl Chain {
    /// `frames` is the most that one call to `process` gets.
    pub fn new(plan: &Plan, frames: usize) -> Self {
        let wet = if plan.surround.is_some() { 1.0 } else { 0.0 };
        Self {
            surround: plan.surround.clone().map(Surround::new),
            wet,
            wanted: wet,
            eq: Equalizer::new(&plan.bands, RATE),
            leveler: Leveler::default(),
            loudness: plan.loudness,
            voice: Voice::new(&plan.voice),
            spoken: VecDeque::with_capacity(2 * frames + 2048),
            voice_bridge: VoiceBridge::default(),
            slider: 0.0,
            gain: plan.gain,
            target: plan.gain,
            work: vec![[0.0; 2]; frames],
        }
    }

    /// Moves to other settings without a click. Turning surround on for the first time allocates, later changes do not.
    pub fn set(&mut self, plan: &Plan) {
        self.eq.set(&plan.bands);
        self.target = plan.gain;
        self.loudness = plan.loudness;
        self.voice.set(&plan.voice);
        self.wanted = 0.0;
        if let Some(f) = &plan.surround {
            self.wanted = 1.0;
            match &mut self.surround {
                Some(s) if self.wet > 0.0 => s.set(f.clone()),
                Some(s) => s.restart(f.clone()),
                None => self.surround = Some(Surround::new(f.clone())),
            }
        }
    }

    pub fn process(&mut self, input: &[[f32; CHANNELS]], output: &mut [[f32; 2]]) {
        assert_eq!(input.len(), output.len());
        for (i, o) in input.chunks(self.work.len()).zip(output.chunks_mut(self.work.len())) {
            self.part(i, o);
        }
    }

    /// Nothing is left of the sound before, so silence stays silence.
    fn at_rest(&self) -> bool {
        self.surround.as_ref().is_none_or(Surround::at_rest)
            && self.wet == self.wanted
            && self.voice.idle()
            && self.spoken.is_empty()
            && self.voice_bridge.idle()
            && self.leveler.at_rest(self.loudness)
            && self.eq.at_rest()
    }

    fn part(&mut self, input: &[[f32; CHANNELS]], output: &mut [[f32; 2]]) {
        // Most channels are silent most of the time.
        if input.iter().flatten().fold(true, |all, x| all & (*x == 0.0)) && self.at_rest() {
            if let Some(s) = &mut self.surround {
                s.wait(input.len());
            }
            self.gain = self.target;
            self.voice_bridge.last = [0.0; 2];
            return output.fill([0.0; 2]);
        }
        let wet = match &mut self.surround {
            Some(s) if self.wet > 0.0 || self.wanted > 0.0 => {
                s.process(input, output);
                true
            }
            _ => false,
        };
        if !wet {
            for (o, i) in output.iter_mut().zip(input) {
                *o = downmix(i);
            }
        } else if self.wet < 1.0 || self.wanted < 1.0 {
            let step = if self.wanted > 0.0 { 1.0 / FADE } else { -1.0 / FADE };
            for (o, i) in output.iter_mut().zip(input) {
                let d = downmix(i);
                *o = [d[0] + (o[0] - d[0]) * self.wet, d[1] + (o[1] - d[1]) * self.wet];
                self.wet = (self.wet + step).clamp(0.0, 1.0);
            }
        }
        if !self.voice.idle() {
            // If effects return mid-handoff, first finish the short blend to
            // live input. Starting another cleaner with an old partial queue
            // would splice delayed and current sound at an arbitrary phase.
            let prefix = output.len().min(self.voice_bridge.handoff_left);
            if prefix != 0 {
                self.voice_bridge.handoff(&mut self.spoken, &mut output[..prefix]);
                self.voice_bridge.smooth(&mut output[..prefix]);
                self.voice_bridge.last = output[prefix - 1];
            }
            if prefix < output.len() {
                self.speak(&mut output[prefix..]);
            }
        } else if !self.spoken.is_empty() || !self.voice_bridge.idle() {
            self.voice_bridge.handoff(&mut self.spoken, output);
            self.voice_bridge.smooth(output);
        }
        if let Some(last) = output.last() {
            self.voice_bridge.last = *last;
        }
        self.eq.process(output);
        if !self.leveler.idle(self.loudness) {
            self.leveler.process(output, self.loudness, self.slider);
        }
        if self.gain != self.target {
            for o in output.iter_mut() {
                self.gain += (self.target - self.gain) / (GAIN * RATE);
                *o = o.map(|x| (x as f64 * self.gain) as f32);
            }
            if (self.gain - self.target).abs() < 1e-6 {
                self.gain = self.target;
            }
        } else if self.gain != 1.0 {
            for o in output.iter_mut() {
                *o = o.map(|x| (x as f64 * self.gain) as f32);
            }
        }
    }
}

impl Chain {
    /// The voice effects give sound in blocks, but here as much has to come out as went in. What is missing is filled up
    /// with silence once, and that is the delay from then on.
    fn speak(&mut self, sound: &mut [[f32; 2]]) {
        let spoken = &mut self.spoken;
        self.voice.process(sound, |x| spoken.extend(x));
        let ready = spoken.len().min(sound.len());
        let missing = sound.len() - ready;
        self.voice_bridge.gap(&mut sound[..missing]);
        for (s, x) in sound[missing..].iter_mut().zip(spoken.drain(..ready)) {
            *s = x;
        }
        self.voice_bridge.smooth(&mut sound[missing..]);
    }
}

/// 7.1 to stereo, the usual way: the LFE channel is left out.
fn downmix(x: &[f32; CHANNELS]) -> [f32; 2] {
    const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let c = K * x[2];
    [x[0] + c + K * (x[4] + x[6]), x[1] + c + K * (x[5] + x[7])]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize) -> Vec<[f32; CHANNELS]> {
        (0..n)
            .map(|i| {
                let v = (i as f32 * 0.03).sin() * 0.2;
                [v, v, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            })
            .collect()
    }

    fn run(c: &mut Chain, x: &[[f32; CHANNELS]]) -> Vec<[f32; 2]> {
        let mut y = vec![[0.0; 2]; x.len()];
        for (x, y) in x.chunks(480).zip(y.chunks_mut(480)) {
            c.process(x, y);
        }
        y
    }

    #[test]
    fn a_flat_plan_leaves_stereo_untouched() {
        let x = tone(5000);
        let y = run(&mut Chain::new(&Plan::default(), 480), &x);
        assert!(x.iter().zip(&y).all(|(x, y)| x[0] == y[0] && x[1] == y[1]));
    }

    #[test]
    fn the_equaliser_switch_turns_the_tone_sliders_off_too() {
        let plan = |on: bool| {
            let on_or_off = |v: f64| serde_json::json!({ "enabled": true, "value": v });
            let band = serde_json::json!({ "enabled": true, "qFactor": 1.0, "frequency": 100.0, "gain": 3.0, "type": "peakingEQ" });
            let mut eq = serde_json::json!({ "enabled": on });
            for i in 1..=BANDS {
                eq[format!("filter{i}")] = band.clone();
            }
            let place = serde_json::json!({ "position": 0.0, "gain": 0.0 });
            let names = [
                "frontLeft",
                "frontRight",
                "center",
                "subWoofer",
                "rearLeft",
                "rearRight",
                "sideLeft",
                "sideRight",
            ];
            let places: std::collections::BTreeMap<_, _> = names.map(|n| (n, place.clone())).into();
            let preset = serde_json::json!({
                "parametricEQ": eq, "bassBoostState": on_or_off(4.0), "voiceClarityState": on_or_off(2.0),
                "trebleBoostState": on_or_off(1.0), "smartVolume": { "enabled": false, "volumeLevel": 0.0, "loudness": "balanced" },
                "generalGain": 6.0, "virtualSurroundState": false, "virtualSurroundChannels": places, "reverbGainDB": 0.0,
                "formFactor": "headphones", "globalEnableState": true
            });
            Plan::new(&serde_json::from_value(preset).unwrap(), None, 1.0)
        };
        assert!(plan(true).bands.iter().all(|b| b.enabled));
        let off = plan(false);
        assert!(off.bands.iter().all(|b| !b.enabled));
        assert!((off.gain - db(6.0)).abs() < 1e-9); // the volume boost has a panel of its own
    }

    #[test]
    fn every_change_is_smooth_and_ends_where_a_fresh_chain_would_be() {
        let filters = Arc::new(Filters::new(&Settings::default()).unwrap());
        let mut loud = Plan {
            gain: 0.5,
            ..Plan::default()
        };
        loud.bands[0] = Band {
            enabled: true,
            gain: 6.0,
            frequency: 200.0,
            ..OFF
        };
        let round = Plan {
            surround: Some(filters),
            ..loud.clone()
        };
        let plans = [Plan::default(), round.clone(), loud, round, Plan::default()];
        let x = tone(24000);
        let mut c = Chain::new(&plans[0], 480);
        for p in &plans {
            c.set(p);
            let got = run(&mut c, &x);
            let fresh = run(&mut Chain::new(p, 480), &x);
            // The input starts again from zero phase each time, so only the settled end is comparable.
            for (a, b) in got[20000..].iter().zip(&fresh[20000..]) {
                assert!((a[0] - b[0]).abs() < 1e-4, "{} should be {}", a[0], b[0]);
            }
        }
        // Again, with changes in the middle of the sound
        let mut c = Chain::new(&plans[0], 480);
        let long = tone(24000 * plans.len());
        let mut out = vec![];
        for (p, x) in plans.iter().zip(long.chunks(24000)) {
            c.set(p);
            out.extend(run(&mut c, x));
        }
        let step = out[4800..].windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        // The volume arrives before the equaliser, so for a moment full volume meets the 6 dB boost. A click is far steeper.
        assert!(step < 0.2 * 0.03 * 2.0 * 1.1, "step {step}");
    }

    #[test]
    fn surround_turned_on_again_does_not_replay_old_sound() {
        let on = Plan {
            surround: Some(Arc::new(Filters::new(&Settings::default()).unwrap())),
            ..Plan::default()
        };
        let mut c = Chain::new(&on, 480);
        run(&mut c, &tone(9600));
        c.set(&Plan::default());
        run(&mut c, &tone(9600));
        c.set(&on);
        let y = run(&mut c, &vec![[0.0; CHANNELS]; 9600]);
        assert!(y.iter().flatten().all(|v| *v == 0.0));
    }

    fn synthetic_tones(hz: &[f64], frames: usize) -> Vec<[f32; CHANNELS]> {
        (0..frames)
            .map(|i| {
                let v = hz.iter().map(|f| (std::f64::consts::TAU * f * i as f64 / RATE).cos() * 0.2).sum::<f64>() as f32;
                [v, v, 0., 0., 0., 0., 0., 0.]
            })
            .collect()
    }

    fn voice_plan(settings: voice::Settings) -> Plan {
        Plan {
            voice: settings,
            ..Plan::default()
        }
    }

    #[test]
    fn switching_chat_cleaners_has_no_hard_edge() {
        let plain = voice_plan(voice::Settings {
            knock: 0.01,
            ..voice::Settings::OFF
        });
        let ai = voice_plan(voice::Settings {
            clean: Some(1.0),
            ..voice::Settings::OFF
        });
        let flat = Plan::default();
        // Vary the alignment of the old cleaner's 128-frame hop and new one's 480-frame hop.
        for packet in [127, 333, 480, 511, 960] {
            let x = synthetic_tones(&[250.], packet * 60);
            for to in [&flat, &ai] {
                for at in 12..16 {
                    let mut c = Chain::new(&plain, packet);
                    let mut y = vec![[0.; 2]; x.len()];
                    for (i, (a, b)) in x.chunks(packet).zip(y.chunks_mut(packet)).enumerate() {
                        if i == at {
                            c.set(to);
                        }
                        c.process(a, b);
                    }
                    let start = (at - 1) * packet;
                    let end = ((at + 8) * packet).min(y.len());
                    let step = y[start..end].windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
                    assert!(step < 0.035, "packet={packet} at={at} ai={} jump={step}", to.voice.clean.is_some());
                }
            }
        }
    }

    #[test]
    fn repeated_cleaner_toggles_return_to_undelayed_flat() {
        let off = Plan::default();
        let plain = voice_plan(voice::Settings {
            knock: 0.01,
            ..voice::Settings::OFF
        });
        let ai = voice_plan(voice::Settings {
            clean: Some(1.),
            ..voice::Settings::OFF
        });
        let order = [&off, &plain, &ai, &off, &ai, &plain];
        let x = synthetic_tones(&[250.], 28_800);
        for blocks in [&[480][..], &[127][..], &[333][..], &[1, 479, 64, 200, 480, 17][..]] {
            for every in [4800, 1300, 700, 250] {
                let mut c = Chain::new(&off, 480);
                let mut y = vec![[0.; 2]; x.len()];
                let (mut at, mut n, mut now) = (0, 0, 0);
                while at < x.len() {
                    let plan = if at < 24_000 { at / every % order.len() } else { 0 };
                    if plan != now {
                        c.set(order[plan]);
                        now = plan;
                    }
                    let end = (at + blocks[n % blocks.len()]).min(x.len());
                    c.process(&x[at..end], &mut y[at..end]);
                    at = end;
                    n += 1;
                }
                let step = y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
                assert!(step < 0.035, "blocks {blocks:?}, every {every}, step {step}");
                assert!(x[26_400..].iter().zip(&y[26_400..]).all(|(x, y)| x[..2] == y[..]));
            }
        }
    }

    #[test]
    fn impact_immediately_after_switch_from_quiet_is_still_suppressed() {
        // Quiet real history before enabling the reducer, then a deterministic broadband impact.
        let mut x = vec![[0.; CHANNELS]; 480 * 40];
        let start = 480 * 20;
        let mut noise = 1u32;
        for i in 0..800 {
            noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = ((noise >> 8) as f32 / 8_388_608. - 1.) * 0.3 * (-(i as f32) / 180.).exp();
            x[start + 480 + i][0] = v;
            x[start + 480 + i][1] = v;
        }
        let power = |knock| {
            let mut c = Chain::new(&Plan::default(), 480);
            run(&mut c, &x[..start]);
            c.set(&voice_plan(voice::Settings {
                steady: 0.0001,
                knock,
                ..voice::Settings::OFF
            }));
            let y = run(&mut c, &x[start..]);
            y[..2400].iter().map(|v| v[0] * v[0]).sum::<f32>()
        };
        let down = 10. * (power(0.) / power(1.)).log10();
        assert!(down > 6., "early genuine impact reduced by only {down} dB");
    }
}
