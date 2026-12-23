//! From packets of one channel to a steady stream for the output device. No Windows code, so timing can be tested.
//!
//! The virtual device and the real one run on different clocks. The backlog of every source is held at `TARGET`
//! by reading very slightly faster or slower than real time.
use rustysteel_dsp::{
    chain::{Chain, Plan},
    surround::CHANNELS,
};

/// Backlog to keep after each write, in frames.
const TARGET: usize = 240;
/// Backlog on top of the target that is thrown away at once instead of slowly.
const EXCESS: usize = 1920;
/// Most frames ever queued in the output device.
pub const LEAD: usize = 720;
/// While more than this is queued in the output device, there is time to wait for a late packet.
pub const SPARE: usize = 96;
/// Largest packet processed in one go.
pub const PACKET: usize = 1024;
/// Room for a second of sound, so that nothing is allocated while sound runs.
const ROOM: usize = 48_000;

pub(crate) const TAPS: usize = 32;
const PHASES: usize = 256;

/// Band limited interpolation: straight lines between samples would dull the treble, up to 6 dB at 16 kHz.
pub(crate) struct Table(Vec<[f32; TAPS]>);

impl Table {
    pub(crate) fn new() -> Self {
        use std::f64::consts::PI;
        let row = |p: usize| {
            let t: [f64; TAPS] = std::array::from_fn(|i| {
                let x = i as f64 - (TAPS / 2 - 1) as f64 - p as f64 / PHASES as f64;
                let s = if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) };
                // Blackman window
                let w = x / (TAPS / 2) as f64;
                s * (0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos())
            });
            let sum: f64 = t.iter().sum();
            t.map(|v| (v / sum) as f32)
        };
        Self((0..=PHASES).map(row).collect())
    }

    /// The sound `at` (0 to 1) of the way from the middle sample of `x` to the next one.
    pub(crate) fn read<const N: usize>(&self, x: &[[f32; N]; TAPS], at: f64) -> [f32; N] {
        let p = at * PHASES as f64;
        let i = (p as usize).min(PHASES - 1);
        let k = (p - i as f64) as f32;
        let mut out = [0f32; N];
        for ((x, a), b) in x.iter().zip(&self.0[i]).zip(&self.0[i + 1]) {
            let h = a + (b - a) * k;
            for (o, x) in out.iter_mut().zip(x) {
                *o += x * h;
            }
        }
        out
    }
}

pub struct Source {
    chain: Chain,
    table: Table,
    /// Processed sound not played yet, from `at` on
    queue: Vec<[f32; 2]>,
    at: usize,
    part: f64,
    live: bool,
    backlog: f64,
    speed: f64,
    /// The volume of the channel is applied here, and not before the sound arrives.
    pub own_volume: bool,
    /// Linear, now and where it goes
    gain: f32,
    wanted: f32,
    pub underruns: u32,
    pub cuts: u32,
}

impl Source {
    pub fn new(plan: &Plan, own_volume: bool) -> Self {
        let mut queue = Vec::with_capacity(ROOM);
        queue.resize(TAPS, [0.0; 2]);
        Self {
            chain: Chain::new(plan, PACKET),
            table: Table::new(),
            queue,
            at: 0,
            part: 0.0,
            live: false,
            backlog: 0.0,
            speed: 1.0,
            own_volume,
            gain: if own_volume { 0.0 } else { 1.0 }, // up from silence rather than down from too loud
            wanted: 1.0,
            underruns: 0,
            cuts: 0,
        }
    }

    pub fn set(&mut self, plan: &Plan) {
        self.chain.set(plan);
    }

    /// Volume of the virtual channel in dB, minus infinity for silence.
    pub fn set_slider(&mut self, db: f32) {
        // What was done before the sound arrived, see `Leveler::process`
        self.chain.slider = if self.own_volume { 0.0 } else { db.max(-96.0) as f64 };
        self.wanted = if self.own_volume { 10f32.powf(db / 20.0) } else { 1.0 };
    }

    /// Frames that can still be read.
    fn ready(&self) -> usize {
        (self.queue.len() - self.at).saturating_sub(TAPS)
    }

    /// True when a write of `frames` would run dry, so it is worth waiting for a late packet.
    pub fn short(&self, frames: usize) -> bool {
        self.live && self.ready() < frames + 2
    }

    pub fn push(&mut self, input: &[[f32; CHANNELS]]) {
        for input in input.chunks(PACKET) {
            if self.queue.len() + input.len() > ROOM {
                self.queue.drain(..self.at);
                self.at = 0;
            }
            if self.queue.len() + input.len() > ROOM {
                // Nobody reads: the output is stuck. Keep the newest sound only.
                self.queue.drain(..ROOM / 2);
                self.cuts += 1;
            }
            let old = self.queue.len();
            self.queue.resize(old + input.len(), [0.0; 2]);
            self.chain.process(input, &mut self.queue[old..]);
        }
    }

    /// Adds the next frames to `out`.
    pub fn mix(&mut self, out: &mut [[f32; 2]]) {
        let need = out.len() + TARGET;
        if !self.live {
            if self.ready() < need {
                return;
            }
            self.at += self.ready() - need;
            self.live = true;
            self.backlog = TARGET as f64;
        } else if self.ready() > need + EXCESS {
            self.at += self.ready() - need;
            self.cuts += 1;
        }
        self.backlog += (self.ready() as f64 - out.len() as f64 - self.backlog) * 0.02;
        self.speed = 1.0 + ((self.backlog - TARGET as f64) * 2e-5).clamp(-0.003, 0.003);
        for o in out {
            if self.ready() == 0 {
                self.live = false;
                self.underruns += 1;
                return;
            }
            let x = self.queue[self.at..][..TAPS].try_into().expect("a whole window");
            let v = self.table.read(x, self.part);
            self.gain += (self.wanted - self.gain) * 0.004; // about 5 ms
            o[0] += v[0] * self.gain;
            o[1] += v[1] * self.gain;
            self.part += self.speed;
            self.at += self.part as usize;
            self.part = self.part.fract();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn level(y: &[[f32; 2]]) -> f64 {
        (y.iter().map(|v| (v[0] as f64).powi(2)).sum::<f64>() / y.len() as f64 * 2.0).sqrt()
    }

    /// Plays a tone the way the engine does, on a simulated timeline counted in output frames. Packets of 480 arrive
    /// on a clock that is off by `drift` and starts at `phase`. The device asks for more every 480 frames.
    fn play(hertz: f64, drift: f64, phase: f64, seconds: usize) -> (Source, Vec<[f32; 2]>) {
        let mut s = Source::new(&Plan::default(), false);
        let (mut made, mut out) = (0usize, vec![]);
        let (mut wake, mut end) = (0.0, LEAD as f64); // when the device asks, and when it runs dry
        while out.len() < seconds * 48000 {
            let mut now = wake;
            loop {
                while phase + made as f64 / (1.0 + drift) <= now {
                    let p: Vec<[f32; CHANNELS]> = (made..made + 480)
                        .map(|k| {
                            let v = (std::f64::consts::TAU * hertz * k as f64 / 48000.0).sin() as f32 * 0.5;
                            [v, v, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                        })
                        .collect();
                    s.push(&p);
                    made += 480;
                }
                let queued = end - now;
                if !s.short(LEAD - queued as usize) || queued <= SPARE as f64 {
                    break;
                }
                now += 15.0;
            }
            assert!(end > now, "the device ran dry");
            let mut b = vec![[0.0; 2]; LEAD - (end - now) as usize];
            s.mix(&mut b);
            end += b.len() as f64;
            out.extend(b);
            wake += 480.0;
        }
        (s, out)
    }

    #[test]
    fn clocks_that_differ_never_run_dry() {
        for (drift, phase) in [-0.0005, 0.0, 0.0005].into_iter().flat_map(|d| (0..8).map(move |p| (d, p as f64 * 60.0))) {
            let (s, y) = play(1000.0, drift, phase, 20);
            assert_eq!((s.underruns, s.cuts), (0, 0), "drift {drift}, phase {phase}");
            let step = y[2000..].windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
            assert!(step < 0.5 * 0.1309 * 1.02, "a jump of {step} at drift {drift}");
        }
    }

    #[test]
    fn the_slider_turns_the_sound_down() {
        for (own, db, expected) in [
            (true, -12.0, 0.2512),
            (true, f32::NEG_INFINITY, 0.0),
            (true, 0.0, 1.0),
            (false, -12.0, 1.0),
        ] {
            let mut s = Source::new(&Plan::default(), own);
            s.set_slider(db);
            let mut y = vec![[0.0; 2]; 480];
            for _ in 0..40 {
                s.push(&[[0.25; CHANNELS]; 480]);
                y.fill([0.0; 2]);
                s.mix(&mut y);
            }
            let plain = {
                let mut s = Source::new(&Plan::default(), false);
                let mut y = vec![[0.0; 2]; 480];
                for _ in 0..40 {
                    s.push(&[[0.25; CHANNELS]; 480]);
                    y.fill([0.0; 2]);
                    s.mix(&mut y);
                }
                y[479][0]
            };
            assert!((y[479][0] / plain - expected).abs() < 0.001, "{own} {db}: {}", y[479][0] / plain);
        }
    }

    #[test]
    fn treble_survives() {
        for f in [100.0, 1000.0, 10000.0, 16000.0, 18000.0] {
            let (_, y) = play(f, 0.0003, 100.0, 4);
            let db = 20.0 * (level(&y[48000..]) / 0.5).log10();
            assert!(db.abs() < 0.1, "{f} Hz: {db} dB");
        }
    }

    #[test]
    fn a_gap_ends_quietly_and_sound_comes_back() {
        let mut s = Source::new(&Plan::default(), false);
        let packet = [[0.25f32; CHANNELS]; 480];
        let mut y = vec![[0.0; 2]; 256];
        s.mix(&mut y);
        assert!(y.iter().all(|v| v[0] == 0.0));
        s.push(&packet);
        s.push(&packet);
        for _ in 0..8 {
            s.mix(&mut y);
        }
        assert_eq!(s.underruns, 1);
        s.push(&packet);
        s.push(&packet);
        y.fill([0.0; 2]);
        s.mix(&mut y);
        assert!(y[200][0] > 0.1);
    }

    #[test]
    fn an_output_that_stops_reading_does_not_eat_memory() {
        let mut s = Source::new(&Plan::default(), false);
        for _ in 0..1000 {
            s.push(&[[0.1; CHANNELS]; 480]);
        }
        assert!(s.queue.capacity() <= ROOM + PACKET);
    }
}
