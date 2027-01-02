//! From packets of one channel to a steady stream for the output device. No Windows code, so timing can be tested.
//!
//! The virtual device and the real one run on different clocks. The backlog of every source is held at `TARGET`
//! by reading very slightly faster or slower than real time.
use rustysteel_dsp::{
    chain::{Chain, Plan},
    surround::CHANNELS,
};
use std::arch::x86_64::*;

/// Backlog to keep after each write, in frames, less the time since the newest packet came: the next one is that much closer.
/// So the way takes the same time at most phases of the two clocks, not up to 10 ms longer at some.
const TARGET: usize = 240;
/// Least backlog, however old the packet is
const LEAST: usize = 24;
/// More of it each time the sound ran dry, up to the most, and back again after a minute without
const STEP: usize = 120;
const MOST: usize = 960;
const MINUTE: usize = 60 * 48_000;
/// Frames for the sound to go away when it runs dry, and to come back
const EASE: usize = 96;
/// Silence of this length before the sound runs dry makes that inaudible, 10 ms.
const NEAR: usize = 480;
/// Frames after the start in which programs and devices still find their pace, 1 s
const EARLY: usize = 48_000;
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
    /// `read` for two channels, four times as fast
    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn pair_fast(&self, x: &[[f32; 2]; TAPS], at: f64) -> [f32; 2] {
        let p = at * PHASES as f64;
        let i = (p as usize).min(PHASES - 1);
        let k = _mm256_set1_ps((p - i as f64) as f32);
        let (a, b) = (&self.0[i], &self.0[i + 1]);
        let mut sum = [_mm256_setzero_ps(); 2];
        for n in (0..TAPS).step_by(8) {
            // SAFETY: eight numbers from `n` on are in both rows, and eight pairs in `x`, each pair two numbers side by side.
            unsafe {
                let (a, b) = (_mm256_loadu_ps(a.as_ptr().add(n)), _mm256_loadu_ps(b.as_ptr().add(n)));
                let h = _mm256_fmadd_ps(_mm256_sub_ps(b, a), k, a);
                // Each number twice, for left and right
                let (low, high) = (_mm256_unpacklo_ps(h, h), _mm256_unpackhi_ps(h, h));
                let h = [_mm256_permute2f128_ps::<0x20>(low, high), _mm256_permute2f128_ps::<0x31>(low, high)];
                for (j, (s, h)) in sum.iter_mut().zip(h).enumerate() {
                    *s = _mm256_fmadd_ps(_mm256_loadu_ps(x.as_ptr().add(n + 4 * j).cast()), h, *s);
                }
            }
        }
        let s = _mm256_add_ps(sum[0], sum[1]);
        let s = _mm_add_ps(_mm256_castps256_ps128(s), _mm256_extractf128_ps::<1>(s));
        let s = _mm_add_ps(s, _mm_movehl_ps(s, s));
        [_mm_cvtss_f32(s), _mm_cvtss_f32(_mm_movehdup_ps(s))]
    }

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
    /// Backlog wanted now for a packet that has just come
    target: usize,
    /// Frames since the newest packet, on average
    age_of_packets: f64,
    /// Frames since the sound ran dry
    steady: usize,
    /// Frames since the start
    age: usize,
    /// Frames in `queue` up to the last one that is not silence
    heard: usize,
    /// Frames of silence played since then
    quiet: usize,
    /// Last frame that went out, and how much of it is still to go
    last: [f32; 2],
    ending: usize,
    /// Frames since the sound came back
    rising: usize,
    vector: bool,
    backlog: f64,
    speed: f64,
    /// Linear, now and where it goes
    gain: f32,
    wanted: f32,
    /// Times that sound was missing in the middle of sound. Running dry in silence or right after the start is not heard.
    pub underruns: u32,
    pub cuts: u32,
}

impl Source {
    pub fn new(plan: &Plan) -> Self {
        let mut queue = Vec::with_capacity(ROOM);
        queue.resize(TAPS, [0.0; 2]);
        Self {
            chain: Chain::new(plan, PACKET),
            table: Table::new(),
            queue,
            at: 0,
            part: 0.0,
            live: false,
            target: TARGET,
            age_of_packets: 0.0,
            steady: 0,
            age: 0,
            heard: 0,
            quiet: NEAR,
            last: [0.0; 2],
            ending: 0,
            rising: 0,
            vector: is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"),
            backlog: 0.0,
            speed: 1.0,
            gain: 0.0, // up from silence rather than down from too loud
            wanted: 1.0,
            underruns: 0,
            cuts: 0,
        }
    }

    pub fn set(&mut self, plan: &Plan) {
        self.chain.set(plan);
    }

    /// `done` is the volume in dB that the sound went through before it came here, see `Leveler::process`, and `gain` the
    /// linear one that is still missing.
    pub fn set_volume(&mut self, done: f32, gain: f32) {
        self.chain.slider = done.max(-96.0) as f64;
        self.wanted = gain;
    }

    /// Starts over with the next sound. For when nothing will be read for a while, and all that is left is silence.
    pub fn rest(&mut self) {
        self.at = self.queue.len() - TAPS;
        self.part = 0.0;
        self.live = false;
        self.target = TARGET;
        self.steady = 0;
        self.age = 0;
        self.quiet = NEAR;
        self.ending = 0;
    }

    /// Frames that can still be read.
    pub(crate) fn ready(&self) -> usize {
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
                self.heard = self.heard.saturating_sub(self.at);
                self.at = 0;
            }
            if self.queue.len() + input.len() > ROOM {
                // Nobody reads: the output is stuck. Keep the newest sound only.
                self.queue.drain(..ROOM / 2);
                self.heard = self.heard.saturating_sub(ROOM / 2);
                self.cuts += 1;
            }
            let old = self.queue.len();
            self.queue.resize(old + input.len(), [0.0; 2]);
            self.chain.process(input, &mut self.queue[old..]);
            if self.queue[old..].iter().flatten().fold(false, |any, x| any | (*x != 0.0)) {
                self.heard = self.queue.len();
            }
        }
    }

    /// Adds the next frames to `out`. `age`: frames since the newest packet came
    pub fn mix(&mut self, out: &mut [[f32; 2]], age: usize) {
        self.age = self.age.saturating_add(out.len());
        self.steady += out.len();
        if self.steady > MINUTE {
            self.steady = 0;
            self.target = (self.target - STEP / 2).max(TARGET);
        }
        let age = age.min(self.target) as f64;
        self.age_of_packets = if self.live {
            self.age_of_packets + (age - self.age_of_packets) * 0.02
        } else {
            age
        };
        let target = (self.target as f64 - self.age_of_packets).max(LEAST as f64);
        let need = out.len() + target as usize;
        if !self.live {
            if self.ready() < need {
                return self.end(out);
            }
            self.at += self.ready() - need;
            self.live = true;
            self.backlog = target;
            self.rising = 0;
        } else if self.ready() > need + EXCESS {
            self.at += self.ready() - need;
            self.cuts += 1;
        }
        self.backlog += (self.ready() as f64 - out.len() as f64 - self.backlog) * 0.02;
        self.speed = 1.0 + ((self.backlog - target) * 2e-5).clamp(-0.003, 0.003);
        let done = if self.at >= self.heard {
            self.skip(out.len())
        } else if self.vector {
            // SAFETY: `vector` is only set when the processor has both.
            unsafe { self.play_fast(out) }
        } else {
            self.play::<false>(out)
        };
        if done < out.len() {
            self.live = false;
            if self.quiet < NEAR {
                self.target = (self.target + STEP).min(MOST);
                self.steady = 0;
                self.underruns += (self.age > EARLY) as u32;
            }
            self.end(&mut out[done..]);
        }
    }

    /// Goes past silence. Returns how many frames there were.
    fn skip(&mut self, frames: usize) -> usize {
        self.gain = self.wanted;
        self.ending = 0;
        self.rising = EASE;
        self.quiet = self.quiet.saturating_add(frames);
        for i in 0..frames {
            if self.ready() == 0 {
                return i;
            }
            self.step();
        }
        frames
    }

    /// Lets the last frame fade away, because a sudden end is a click.
    fn end(&mut self, out: &mut [[f32; 2]]) {
        for o in out.iter_mut().take(self.ending) {
            self.ending -= 1;
            let k = self.ending as f32 / EASE as f32;
            o[0] += self.last[0] * k;
            o[1] += self.last[1] * k;
        }
    }

    #[inline(always)]
    fn step(&mut self) {
        self.part += self.speed;
        self.at += self.part as usize;
        self.part = self.part.fract();
    }

    /// The same code as `play`, compiled for wider registers.
    #[target_feature(enable = "avx2,fma")]
    fn play_fast(&mut self, out: &mut [[f32; 2]]) -> usize {
        self.play::<true>(out)
    }

    /// Adds as many frames as there are, and returns their number. `F`: with AVX2 and FMA
    #[inline(always)]
    fn play<const F: bool>(&mut self, out: &mut [[f32; 2]]) -> usize {
        self.quiet = 0;
        for (i, o) in out.iter_mut().enumerate() {
            if self.ready() == 0 {
                return i;
            }
            let x = self.queue[self.at..][..TAPS].try_into().expect("a whole window");
            let v = if F {
                // SAFETY: `F` is only true when the processor has both.
                unsafe { self.table.pair_fast(x, self.part) }
            } else {
                self.table.read(x, self.part)
            };
            self.gain += (self.wanted - self.gain) * 0.004; // about 5 ms
            let mut gain = self.gain;
            if self.rising < EASE {
                self.rising += 1;
                gain *= self.rising as f32 / EASE as f32;
            }
            self.last = v.map(|v| v * gain);
            self.ending = EASE;
            o[0] += self.last[0];
            o[1] += self.last[1];
            self.step();
        }
        out.len()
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
        let mut s = Source::new(&Plan::default());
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
            let newest = phase + (made as f64 - 480.0) / (1.0 + drift);
            let age = if made > 0 { now - newest } else { 0.0 };
            s.mix(&mut b, age as usize);
            // The sound is never held back for longer than the packets make necessary.
            let held = age + s.ready() as f64;
            assert!(
                drift != 0.0 || out.len() < 10 * 48000 || held < age.max(TARGET as f64) + 40.0,
                "phase {phase}: {held} frames"
            );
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
        for (done, gain) in [(0.0, 0.25), (f32::NEG_INFINITY, 0.0), (0.0, 1.0), (-12.0, 1.8)] {
            let mut s = Source::new(&Plan::default());
            s.set_volume(done, gain);
            let mut y = vec![[0.0; 2]; 480];
            for _ in 0..40 {
                s.push(&[[0.25; CHANNELS]; 480]);
                y.fill([0.0; 2]);
                s.mix(&mut y, 0);
            }
            let plain = {
                let mut s = Source::new(&Plan::default());
                let mut y = vec![[0.0; 2]; 480];
                for _ in 0..40 {
                    s.push(&[[0.25; CHANNELS]; 480]);
                    y.fill([0.0; 2]);
                    s.mix(&mut y, 0);
                }
                y[479][0]
            };
            assert!((y[479][0] / plain - gain).abs() < 0.001, "{done} {gain}: {}", y[479][0] / plain);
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
        let mut s = Source::new(&Plan::default());
        let packet = [[0.25f32; CHANNELS]; 480];
        let mut y = vec![[0.0; 2]; 256];
        s.mix(&mut y, 0);
        assert!(y.iter().all(|v| v[0] == 0.0));
        for early in [true, false] {
            s.push(&packet);
            s.push(&packet);
            for _ in 0..8 {
                s.mix(&mut y, 0);
            }
            // The first second does not count.
            assert_eq!(s.underruns, !early as u32);
            s.age = EARLY;
        }
        s.push(&packet);
        s.push(&packet);
        y.fill([0.0; 2]);
        s.mix(&mut y, 0);
        assert!(y[200][0] > 0.1);
    }

    #[test]
    fn late_packets_do_not_click_and_make_it_more_careful() {
        let mut s = Source::new(&Plan::default());
        let mut made = 0;
        let mut out = vec![];
        let mut go = |s: &mut Source, rounds: usize, missing: usize| {
            for r in 0..rounds {
                // `missing` packets come late, all at once
                let n = if r < missing {
                    0
                } else if r == missing {
                    missing + 1
                } else {
                    1
                };
                for _ in 0..n {
                    let p: Vec<_> = (made..made + 480).map(|i| [(i as f64 * 0.05).sin() as f32 * 0.5; CHANNELS]).collect();
                    s.push(&p);
                    made += 480;
                }
                let mut y = vec![[0.0; 2]; 480];
                s.mix(&mut y, 0);
                out.extend(y);
            }
        };
        go(&mut s, 200, 0);
        assert_eq!((s.underruns, s.target), (0, TARGET));
        for n in 1..=4 {
            go(&mut s, 100, 2);
            assert_eq!(s.underruns, n);
        }
        assert_eq!(s.target, TARGET + 4 * STEP);
        // One late packet was enough before, and now is not.
        go(&mut s, 100, 1);
        assert_eq!(s.underruns, 4);
        go(&mut s, 100 * 60 * 10, 0);
        assert_eq!((s.underruns, s.target), (4, TARGET));
        // Plain stereo mixes the centre and the sides in, 1 + 3 * 0.707 times the tone.
        let steepest = 0.5 * 0.05 * 3.13;
        let step = out.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        assert!(step < steepest * 1.6, "a jump of {step}, the tone has {steepest}");
    }

    #[test]
    fn both_ways_to_read_agree() {
        if !is_x86_feature_detected!("avx2") || !is_x86_feature_detected!("fma") {
            return;
        }
        let t = Table::new();
        let x: [[f32; 2]; TAPS] = std::array::from_fn(|i| [(i as f32 * 0.7).sin(), (i as f32 * 1.3).cos()]);
        for at in [0.0, 0.001, 0.3, 0.77, 0.9999] {
            // SAFETY: checked above.
            let (a, b) = (t.read(&x, at), unsafe { t.pair_fast(&x, at) });
            assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6, "{a:?} {b:?}");
        }
    }

    #[test]
    fn silence_comes_and_goes_without_a_trace() {
        // The same sound twice, once with a second of real silence in it and once with the faintest noise instead
        let play = |floor: f32| -> Vec<[f32; 2]> {
            let mut s = Source::new(&Plan::default());
            let mut out = vec![];
            for r in 0..300 {
                let on = !(100..200).contains(&r);
                let p: Vec<_> = (0..480)
                    .map(|i| {
                        let v = if on { ((r * 480 + i) as f32 * 0.05).sin() * 0.5 } else { floor };
                        [v, v, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                    })
                    .collect();
                s.push(&p);
                let mut y = vec![[0.0; 2]; 480];
                s.mix(&mut y, 0);
                out.extend(y);
            }
            assert_eq!(s.underruns, 0);
            out
        };
        for (i, (a, b)) in play(0.0).iter().zip(&play(1e-9)).enumerate() {
            // The fade from the very start ends a millionth early in one of them.
            assert!((a[0] - b[0]).abs() < 1e-5, "frame {i}: {} and {}", a[0], b[0]);
        }
    }

    #[test]
    fn independent_source_gain_keeps_other_signal_unchanged() {
        // Two different synthetic signals share a single stereo mix, just as
        // independent virtual playback channels can share a physical output.
        let measure = |game_gain: f32| {
            let mut game = Source::new(&Plan::default());
            let mut chat = Source::new(&Plan::default());
            game.set_volume(0.0, game_gain);
            chat.set_volume(0.0, 1.0);
            let mut energy = [0.0f64; 2];
            for block in 0..100 {
                let left: Vec<_> = (0..480)
                    .map(|i| [((block * 480 + i) as f32 * 0.05).sin() * 0.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
                    .collect();
                let right: Vec<_> = (0..480)
                    .map(|i| [0.0, ((block * 480 + i) as f32 * 0.09).sin() * 0.2, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
                    .collect();
                game.push(&left);
                chat.push(&right);
                let mut mixed = [[0.0; 2]; 480];
                game.mix(&mut mixed, 0);
                chat.mix(&mut mixed, 0);
                if block >= 90 {
                    for sample in mixed {
                        for i in 0..2 {
                            energy[i] += (sample[i] as f64).powi(2);
                        }
                    }
                }
            }
            energy.map(f64::sqrt)
        };
        let full = measure(1.0);
        let quiet = measure(0.25);
        assert!(full.iter().all(|e| *e > 0.0));
        assert!((quiet[0] / full[0] - 0.25).abs() < 0.01);
        assert!((quiet[1] / full[1] - 1.0).abs() < 0.001);
    }

    #[test]
    fn a_rest_leaves_no_old_sound_and_no_extra_delay() {
        let mut s = Source::new(&Plan::default());
        let mut y = vec![[0.0; 2]; 480];
        for _ in 0..50 {
            s.push(&[[0.5; CHANNELS]; 480]);
            s.mix(&mut y, 0);
        }
        s.rest();
        y.fill([0.0; 2]);
        s.mix(&mut y, 0);
        assert!(y.iter().all(|v| *v == [0.0; 2]));
        s.push(&[[0.25; CHANNELS]; 480]);
        s.push(&[[0.25; CHANNELS]; 480]);
        y.fill([0.0; 2]);
        s.mix(&mut y, 0);
        assert!(y[479][0] > 0.0);
        assert!(s.ready() <= TARGET + 2, "{} frames wait", s.ready());
        assert_eq!((s.underruns, s.cuts), (0, 0));
    }

    #[test]
    fn an_output_that_stops_reading_does_not_eat_memory() {
        let mut s = Source::new(&Plan::default());
        for _ in 0..1000 {
            s.push(&[[0.1; CHANNELS]; 480]);
        }
        assert!(s.queue.capacity() <= ROOM + PACKET);
    }
}
