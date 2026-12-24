//! Virtual surround: 7.1 speakers in a small virtual room, rendered for headphones with a measured head.
//!
//! The first 256 taps run directly in time and the rest in blocks through the FFT, so nothing is added to the delay,
//! whatever the size of the buffers handed in.
use crate::{
    db,
    head::{Head, TAPS},
    preset::Speakers,
};
use realfft::{num_complex::Complex32, ComplexToReal, RealFftPlanner, RealToComplex};
use std::{
    arch::x86_64::*,
    sync::{Arc, OnceLock},
};

/// Windows order: front left, front right, centre, LFE, back left, back right, side left, side right.
pub const CHANNELS: usize = 8;
pub(crate) const LFE: usize = 3;
pub(crate) const RATE: f64 = 48_000.0;
const BLOCK: usize = TAPS;
const SPECTRUM: usize = BLOCK + 1;
/// 16 blocks are 85 ms, long enough for the room below.
const PARTS: usize = 16;
pub(crate) const LENGTH: usize = BLOCK * PARTS;
/// Frames to fade to other settings, and between stereo and surround, where nobody expects a change
const FADE: usize = 1024;
const SLOW: usize = 8192;
/// Blocks until nothing of a sound is left: every block is part of two transforms.
const QUIET: usize = PARTS + 1;
/// Room sound against direct sound at 0 dB reverb.
pub(crate) const ROOM_LEVEL: f64 = -17.5;
/// Samples before the first sound, room for the fractional delay filter
const START: f64 = 13.0;
/// Degrees up to which a front speaker is still in front
const WIDEST: f64 = 60.0;
/// How much the middle of the stereo counts against its sides when both cannot be flat, see `Head::agreement`
const MIDDLE: f64 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub head: String,
    /// Degrees, positive to the left. The LFE entry is not used.
    pub angles: [f64; CHANNELS],
    /// dB
    pub gains: [f64; CHANNELS],
    /// Room sound in dB, 0 is normal. `None` turns the room off.
    pub room: Option<f64>,
    /// How much more different the back sounds from the front than on the measured head, see `Head::neutralise`
    pub emphasis: f64,
    /// 0 is the head as measured, 1 takes the colour out completely.
    pub neutral: f64,
    /// For two real speakers in front instead of headphones, see `speakers`.
    pub speakers: bool,
    /// Size of the listener's head against the measured one, `SIZES`. Only for headphones.
    pub size: f64,
}

/// Smallest and largest `Settings::size`
pub const SIZES: (f64, f64) = (0.9, 1.1);

impl Default for Settings {
    fn default() -> Self {
        Self {
            head: "D1".into(),
            angles: [30.0, -30.0, 0.0, 0.0, 150.0, -150.0, 90.0, -90.0],
            gains: [0.0; CHANNELS],
            room: Some(0.0),
            emphasis: 0.4,
            neutral: 1.0,
            speakers: false,
            size: 1.0,
        }
    }
}

impl Settings {
    pub fn with_speakers(mut self, s: &Speakers) -> Self {
        let all = [
            s.front_left,
            s.front_right,
            s.center,
            s.sub_woofer,
            s.rear_left,
            s.rear_right,
            s.side_left,
            s.side_right,
        ];
        self.angles = all.map(|x| x.position);
        self.gains = all.map(|x| x.gain);
        self
    }
}

type Spectrum = [Complex32; SPECTRUM];
/// Quieter than this is silence when it comes to telling stereo from surround, -90 dB.
const FAINT: f32 = 3e-5;
/// Blocks of silence in all channels until surround may turn into stereo again, 3 s. While anything plays, the front would
/// change its sound for no reason that one can hear.
const CALM: usize = 563;

/// Everything the audio thread needs, worked out ahead of time on another thread.
pub struct Filters {
    /// One for each channel, then both front speakers for plain stereo, if that is different
    all: Vec<Response>,
}

struct Response {
    /// Time reversed first block for each ear
    near: [[f32; BLOCK]; 2],
    /// Remaining blocks, per ear and block
    far: [Vec<Spectrum>; 2],
}

impl Filters {
    /// `None` when the head is unknown. Takes some milliseconds.
    pub fn new(s: &Settings) -> Option<Self> {
        // Side by side, because somebody may be moving a speaker and listening.
        let (all, stereo) = std::thread::scope(|t| {
            let stereo = t.spawn(|| stereo(s));
            (responses(s), stereo.join())
        });
        let mut all = all?;
        all.extend(stereo.ok().flatten().into_iter().flatten());
        Some(Self::from_responses(&all))
    }

    fn from_responses(all: &[[Vec<f64>; 2]]) -> Self {
        let fft = &transforms().0;
        let far = |h: &Vec<f64>| {
            let block = |h: &[f64]| {
                let mut t = [0f32; BLOCK * 2];
                for (t, h) in t.iter_mut().zip(h) {
                    *t = (*h / (BLOCK * 2) as f64) as f32; // the inverse transform does not scale
                }
                let mut f = [Complex32::default(); SPECTRUM];
                fft.process(&mut t, &mut f).expect("sizes match");
                f
            };
            h[BLOCK..].chunks(BLOCK).map(block).collect()
        };
        let one = |c: &[Vec<f64>; 2]| Response {
            near: std::array::from_fn(|e| std::array::from_fn(|i| c[e][BLOCK - 1 - i] as f32)),
            far: c.each_ref().map(far),
        };
        Self {
            all: all.iter().map(one).collect(),
        }
    }

    /// What a channel goes through, while there is `stereo` only or not
    #[inline(always)]
    fn channel(&self, c: usize, stereo: bool) -> &Response {
        let c = if stereo && c < 2 && self.all.len() > CHANNELS { CHANNELS + c } else { c };
        &self.all[c]
    }
}

type Transforms = (Arc<dyn RealToComplex<f32>>, Arc<dyn ComplexToReal<f32>>);

/// Planned once, by the first `Filters`, so that the audio thread never has to.
fn transforms() -> &'static Transforms {
    static BOTH: OnceLock<Transforms> = OnceLock::new();
    BOTH.get_or_init(|| {
        let mut plan = RealFftPlanner::new();
        (plan.plan_fft_forward(BLOCK * 2), plan.plan_fft_inverse(BLOCK * 2))
    })
}

/// Adds `h`, moved by a fractional delay, to `out`.
pub(crate) fn add_delayed(out: &mut [f64], h: &[f64], delay: f64, gain: f64) {
    const HALF: i64 = 12;
    let (whole, part) = (delay.floor() as i64, delay.fract());
    // Windowed sinc, with its centre moved by the fraction
    let sinc: Vec<f64> = (-HALF + 1..=HALF)
        .map(|n| {
            let x = n as f64 - part;
            let s = if x.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            s * (0.5 + 0.5 * (std::f64::consts::PI * x / (HALF as f64 + 0.5)).cos())
        })
        .collect();
    for (i, x) in h.iter().enumerate() {
        for (k, s) in sinc.iter().enumerate() {
            let at = whole + i as i64 + k as i64 - HALF + 1;
            if (0..out.len() as i64).contains(&at) {
                out[at as usize] += x * s * gain;
            }
        }
    }
}

/// A sound that has bounced off a wall: less treble with every bounce.
fn dull(h: &[f64], bounces: usize) -> Vec<f64> {
    let mut h = h.to_vec();
    for _ in 0..bounces {
        let mut z = 0.0;
        for x in &mut h {
            z += (*x - z) * 0.55;
            *x = z;
        }
    }
    h
}

pub(crate) fn energy<'a>(h: impl IntoIterator<Item = &'a Vec<f64>>) -> f64 {
    h.into_iter().flatten().map(|x| x * x).sum()
}

/// The chosen head, the same on both sides and without colour
fn listener(s: &Settings) -> Option<Head> {
    let mut head = Head::load(&s.head)?;
    head.mirror();
    if s.size.is_finite() {
        head.resize(s.size.clamp(SIZES.0, SIZES.1));
    }
    head.neutralise(s.emphasis, s.neutral);
    Some(head)
}

/// Impulse response from every speaker to both ears, or to both real speakers.
pub fn responses(s: &Settings) -> Option<Vec<[Vec<f64>; 2]>> {
    if s.speakers {
        return crate::speakers::responses(s);
    }
    let head = listener(s)?;
    let mut front = head.clone();
    let angle = (s.angles[0].abs() + s.angles[1].abs()) / 2.0;
    let pair = angle <= WIDEST && s.neutral > 0.0;
    if pair {
        front.part(angle, 2.9);
    }
    // The room keeps all its times. Its sounds are not alike, so nothing cancels out there.
    let mut direct = head.clone();
    direct.align(START);
    front.align(START);
    if pair {
        // Flat for unrelated sound is not flat for a voice in the middle. The best that one filter can do lies between.
        front.colour(&front.agreement(angle), -MIDDLE * s.neutral);
    }
    let mut all: Vec<[Vec<f64>; 2]> = vec![];
    for (c, angle) in s.angles.iter().enumerate() {
        let mut out = [vec![0.0; LENGTH], vec![0.0; LENGTH]];
        if c == LFE {
            let h = low_pass();
            for o in &mut out {
                add_delayed(o, &h, START, std::f64::consts::FRAC_1_SQRT_2);
            }
        } else {
            let head = if c < 2 { &front } else { &direct };
            for (o, p) in out.iter_mut().zip(head.paths(*angle)) {
                add_delayed(o, &p.filter, START + p.delay, 1.0);
            }
        }
        all.push(out);
    }
    if s.neutral < 1.0 {
        // Same loudness as plain stereo: both front speakers together carry the power of the two input channels.
        let scale = (2.0 / (energy(&all[0]) + energy(&all[1]))).sqrt();
        for (_, h) in all.iter_mut().enumerate().filter(|(c, _)| *c != LFE) {
            h.iter_mut().flatten().for_each(|x| *x *= scale);
        }
    }
    for (c, h) in all.iter_mut().enumerate() {
        h.iter_mut().flatten().for_each(|x| *x *= db(s.gains[c]));
        if let Some(room) = around(&head, s, c) {
            h.iter_mut().flatten().zip(room.iter().flatten()).for_each(|(x, r)| *x += r);
        }
    }
    Some(all)
}

/// The sound of the room for one speaker, as loud as the settings want it. A speaker that comes closer gets louder, the
/// sound of the room does not.
fn around(head: &Head, s: &Settings, c: usize) -> Option<[Vec<f64>; 2]> {
    let level = s.room.filter(|_| c != LFE)?;
    let mut r = room(head, s.angles[c], START, c as u64);
    let scale = db(ROOM_LEVEL + level) / energy(&r).sqrt();
    r.iter_mut().flatten().for_each(|x| *x *= scale);
    Some(r)
}

/// For plain stereo, which was made for two ears or two speakers and not for a head between virtual ones: the sound itself
/// comes through as it is, at the same moment as from the virtual speakers, and only the room is added.
/// `None` when it has to be the same as `responses`: on real speakers, and when somebody put the speakers elsewhere.
pub fn stereo(s: &Settings) -> Option<[[Vec<f64>; 2]; 2]> {
    if s.speakers || s.angles[0].min(-s.angles[1]) < 0.0 || s.angles[0].max(-s.angles[1]) > WIDEST {
        return None;
    }
    let head = listener(s)?;
    Some([0, 1].map(|c| {
        let mut out = around(&head, s, c).unwrap_or_else(|| [vec![0.0; LENGTH], vec![0.0; LENGTH]]);
        let late = START + head.paths(s.angles[c])[c].delay;
        out[c][late.round() as usize] += db(s.gains[c]);
        out
    }))
}

/// Two second order low passes at 120 Hz in a row.
pub(crate) fn low_pass() -> Vec<f64> {
    let band = crate::eq::Band {
        enabled: true,
        q: std::f64::consts::FRAC_1_SQRT_2,
        frequency: 120.0,
        gain: 0.0,
        kind: crate::eq::Kind::LowPass,
    };
    let mut x = vec![[0f32]; 3000];
    x[0] = [1.0];
    crate::eq::Equalizer::<1>::new(&[band, band], RATE).process(&mut x);
    x.iter().map(|x| x[0] as f64).collect()
}

/// First and second reflections of a 5.2 x 4.4 m room, then a short diffuse tail.
pub(crate) fn room(head: &Head, angle: f64, start: f64, seed: u64) -> [Vec<f64>; 2] {
    const HALF_WIDTH: f64 = 2.2;
    const HALF_LENGTH: f64 = 2.6;
    const DISTANCE: f64 = 1.7;
    const OFF: (f64, f64) = (0.13, 0.31); // the listener is not in the exact middle, so reflections do not pile up
    let metre = RATE / 343.0;
    let mut out = [vec![0.0; LENGTH], vec![0.0; LENGTH]];
    let a = angle.to_radians();
    let (x, y) = (DISTANCE * a.sin() + OFF.0, DISTANCE * a.cos() + OFF.1); // x to the left, y to the front
    for nx in -2i32..=2 {
        for ny in -2i32..=2 {
            let bounces = (nx.abs() + ny.abs()) as usize;
            if !(1..=2).contains(&bounces) {
                continue;
            }
            let mirror = |v: f64, n: i32, half: f64| 2.0 * half * n as f64 + if n % 2 == 0 { v } else { -v };
            let (ix, iy) = (mirror(x, nx, HALF_WIDTH) - OFF.0, mirror(y, ny, HALF_LENGTH) - OFF.1);
            let far = ix.hypot(iy);
            let gain = DISTANCE / far * 0.7f64.powi(bounces as i32);
            for (o, p) in out.iter_mut().zip(head.paths(ix.atan2(iy).to_degrees())) {
                add_delayed(o, &dull(&p.filter, bounces), start + p.delay + (far - DISTANCE) * metre, gain);
            }
        }
    }
    // Diffuse tail from 12 ms on, 60 dB down after 0.16 s, unrelated between the ears
    let early = energy(&out);
    let mut noise = 0x9e37_79b9_7f4a_7c15u64 ^ (seed + 1).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let mut tail = [vec![0.0; LENGTH], vec![0.0; LENGTH]];
    for t in &mut tail {
        let mut z = 0.0;
        for (i, t) in t.iter_mut().enumerate().skip((0.012 * RATE) as usize) {
            noise ^= noise << 13;
            noise ^= noise >> 7;
            noise ^= noise << 17;
            let white = noise as f64 / u64::MAX as f64 * 2.0 - 1.0;
            z += (white - z) * 0.4;
            let end = ((LENGTH - i) as f64 / 480.0).min(1.0);
            *t = z * 10f64.powf(-3.0 * i as f64 / RATE / 0.16) * end;
        }
    }
    let scale = (early * 0.35 / energy(&tail)).sqrt();
    let thin = crate::eq::Section::new(
        &crate::eq::Band {
            enabled: true,
            q: std::f64::consts::FRAC_1_SQRT_2,
            frequency: 250.0,
            gain: 0.0,
            kind: crate::eq::Kind::HighPass,
        },
        RATE,
    )
    .expect("a high pass always does something");
    for (o, t) in out.iter_mut().zip(&tail) {
        let mut z = [[0.0; 1]; 2];
        for (o, t) in o.iter_mut().zip(t) {
            // In the bass all reflections come at the same time and pile up to a boom.
            [*o] = thin.run(&mut z, [*o + t * scale]);
        }
    }
    out
}

/// Filters in use, and whether they get plain stereo
#[derive(Clone)]
struct Bank {
    filters: Arc<Filters>,
    stereo: bool,
}

struct Fade {
    to: Bank,
    /// Frames so far, of how many
    at: usize,
    length: usize,
}

pub struct Surround {
    now: Bank,
    next: Option<Fade>,
    waiting: Option<Arc<Filters>>,
    /// Blocks since there was sound in any other channel than the front left and right
    calm: usize,
    /// Blocks since there was sound in any channel
    still: usize,
    /// Last block and the current one, per channel
    input: Vec<[f32; BLOCK * 2]>,
    at: usize,
    /// Blocks of pure silence in a row, per channel. After `QUIET` of them a channel adds nothing and is skipped,
    /// which makes plain stereo cost about a quarter.
    silent: [usize; CHANNELS],
    vector: bool,
    /// Spectra of past input, newest at `newest`
    past: Vec<[Spectrum; PARTS - 1]>,
    newest: usize,
    /// Output of the far blocks for the current block, for `now` and `next`
    far: [[[f32; BLOCK]; 2]; 2],
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    work: Vec<Complex32>,
}

impl Surround {
    pub fn new(filters: Arc<Filters>) -> Self {
        let (forward, inverse) = transforms().clone();
        let work = vec![Complex32::default(); forward.get_scratch_len().max(inverse.get_scratch_len())];
        Self {
            now: Bank { filters, stereo: true },
            next: None,
            waiting: None,
            calm: CALM + 1,
            still: CALM + 1,
            input: vec![[0.0; BLOCK * 2]; CHANNELS],
            at: 0,
            silent: [QUIET; CHANNELS],
            vector: is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma"),
            past: vec![[[Complex32::default(); SPECTRUM]; PARTS - 1]; CHANNELS],
            newest: 0,
            far: [[[0.0; BLOCK]; 2]; 2],
            forward,
            inverse,
            work,
        }
    }

    /// Fades to other filters. The caller keeps its own `Arc`, so that memory is not freed on the audio thread.
    pub fn set(&mut self, filters: Arc<Filters>) {
        self.waiting = Some(filters);
    }

    /// Forgets all past sound and goes on with these filters at once.
    pub fn restart(&mut self, filters: Arc<Filters>) {
        self.now = Bank { filters, stereo: true };
        self.calm = CALM + 1;
        self.still = CALM + 1;
        self.next = None;
        self.waiting = None;
        self.input.fill([0.0; BLOCK * 2]);
        self.past.fill([[Complex32::default(); SPECTRUM]; PARTS - 1]);
        self.far = [[[0.0; BLOCK]; 2]; 2];
        self.silent = [QUIET; CHANNELS];
        self.at = 0;
    }

    /// Nothing is left of any sound, and nothing changes meanwhile.
    pub fn at_rest(&self) -> bool {
        self.silent.iter().all(|s| *s >= QUIET) && self.next.is_none() && self.waiting.is_none()
    }

    /// Instead of `process` for silence while `at_rest`
    pub fn wait(&mut self, frames: usize) {
        self.calm += frames.div_ceil(BLOCK);
        self.still += frames.div_ceil(BLOCK);
        // Nobody hears it change now.
        self.now.stereo |= self.still > CALM;
    }

    /// `input` and `output` have the same number of frames, any number.
    pub fn process(&mut self, input: &[[f32; CHANNELS]], output: &mut [[f32; 2]]) {
        assert_eq!(input.len(), output.len());
        let mut done = 0;
        while done < input.len() {
            let n = (BLOCK - self.at).min(input.len() - done);
            for (c, buf) in self.input.iter_mut().enumerate() {
                let mut peak = 0f32;
                for (b, x) in buf[BLOCK + self.at..].iter_mut().zip(&input[done..done + n]) {
                    *b = x[c];
                    peak = peak.max(x[c].abs());
                }
                if peak > 0.0 {
                    self.silent[c] = 0;
                }
                if peak > FAINT {
                    self.still = 0;
                    if c >= 2 {
                        self.calm = 0;
                    }
                }
            }
            if self.vector {
                // SAFETY: `vector` is only set when the processor has both.
                unsafe { self.frames_fast(&mut output[done..done + n]) }
            } else {
                self.frames::<false>(&mut output[done..done + n]);
            }
            if let Some(f) = &mut self.next {
                f.at += n;
            }
            self.at += n;
            done += n;
            if self.at == BLOCK {
                if self.vector {
                    // SAFETY: as above.
                    unsafe { self.turn_fast() }
                } else {
                    self.turn::<false>();
                }
            }
        }
    }

    /// The same code as `frames`, compiled for wider registers.
    #[target_feature(enable = "avx2,fma")]
    fn frames_fast(&self, out: &mut [[f32; 2]]) {
        self.frames::<true>(out);
    }

    /// `F`: with AVX2 and FMA
    #[inline(always)]
    fn frames<const F: bool>(&self, out: &mut [[f32; 2]]) {
        for (i, o) in out.iter_mut().enumerate() {
            let at = self.at + i;
            *o = self.frame::<F>(&self.now, 0, at);
            if let Some(f) = &self.next {
                let (b, k) = (self.frame::<F>(&f.to, 1, at), (f.at + i) as f32 / f.length as f32);
                *o = [o[0] + (b[0] - o[0]) * k, o[1] + (b[1] - o[1]) * k];
            }
        }
    }

    #[inline(always)]
    fn frame<const F: bool>(&self, f: &Bank, bank: usize, at: usize) -> [f32; 2] {
        let mut out = [self.far[bank][0][at], self.far[bank][1][at]];
        for (c, (buf, silent)) in self.input.iter().zip(&self.silent).enumerate() {
            if *silent < QUIET {
                let h = &f.filters.channel(c, f.stereo).near;
                let x: &[f32; BLOCK] = buf[at + 1..][..BLOCK].try_into().expect("a whole block");
                let y = if F {
                    // SAFETY: `F` is only true when the processor has both.
                    unsafe { ears_fast(x, h) }
                } else {
                    [dot(x, &h[0]), dot(x, &h[1])]
                };
                out[0] += y[0];
                out[1] += y[1];
            }
        }
        out
    }

    /// The same code as `turn`, compiled for wider registers.
    #[target_feature(enable = "avx2,fma")]
    fn turn_fast(&mut self) {
        self.turn::<true>();
    }

    /// At the end of a block: transform it, and work out what the far blocks add to the next one.
    #[inline(always)]
    fn turn<const F: bool>(&mut self) {
        // Fades start and end here only. Their lengths are whole numbers of blocks.
        self.calm += 1;
        self.still += 1;
        if let Some(f) = self.next.take_if(|f| f.at >= f.length) {
            self.now = f.to;
        }
        if self.next.is_none() {
            let other = self.waiting.take().filter(|f| !Arc::ptr_eq(f, &self.now.filters));
            // The other channels sound the same in both, so nothing of them is lost while the front still changes.
            let stereo = if self.now.stereo { self.calm > CALM } else { self.still > CALM };
            if other.is_some() || stereo != self.now.stereo {
                let length = if other.is_some() { FADE } else { SLOW };
                let filters = other.unwrap_or_else(|| self.now.filters.clone());
                self.next = Some(Fade {
                    to: Bank { filters, stereo },
                    at: 0,
                    length,
                });
            }
        }
        self.newest = (self.newest + PARTS - 2) % (PARTS - 1);
        for ((buf, past), silent) in self.input.iter_mut().zip(&mut self.past).zip(&mut self.silent) {
            // All spectra kept are zero already, and stay so.
            if *silent >= QUIET {
                continue;
            }
            *silent += 1;
            let mut t = *buf;
            self.forward
                .process_with_scratch(&mut t, &mut past[self.newest], &mut self.work)
                .expect("sizes match");
            buf.copy_within(BLOCK.., 0);
        }
        for bank in 0..2 {
            let f = match (bank, &self.next) {
                (0, _) => &self.now,
                (_, Some(f)) => &f.to,
                _ => break,
            };
            for ear in 0..2 {
                let mut sum = [Complex32::default(); SPECTRUM];
                for (c, (past, _)) in self.past.iter().zip(&self.silent).enumerate().filter(|(_, (_, s))| **s < QUIET) {
                    for (p, h) in f.filters.channel(c, f.stereo).far[ear].iter().enumerate() {
                        let x = &past[(self.newest + p) % (PARTS - 1)];
                        if F {
                            // SAFETY: `F` is only true when the processor has both.
                            unsafe { add_product_fast(&mut sum, x, h) };
                            continue;
                        }
                        for ((s, x), h) in sum.iter_mut().zip(x).zip(h) {
                            *s += x * h;
                        }
                    }
                }
                sum[0].im = 0.0;
                sum[BLOCK].im = 0.0;
                let mut t = [0f32; BLOCK * 2];
                self.inverse.process_with_scratch(&mut sum, &mut t, &mut self.work).expect("sizes match");
                self.far[bank][ear].copy_from_slice(&t[BLOCK..]);
            }
        }
        self.at = 0;
    }
}

/// Eight sums side by side, which the compiler turns into vector code.
fn dot(a: &[f32; BLOCK], b: &[f32; BLOCK]) -> f32 {
    let mut s = [0f32; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for i in 0..8 {
            s[i] += a[i] * b[i];
        }
    }
    s.iter().sum()
}

/// `dot` for both ears. Four registers for each, so that no addition waits for the one before. Written by hand, because the
/// compiler makes something slower than `dot` of it.
#[target_feature(enable = "avx2,fma")]
#[inline]
fn ears_fast(x: &[f32; BLOCK], h: &[[f32; BLOCK]; 2]) -> [f32; 2] {
    let mut s = [[_mm256_setzero_ps(); 4]; 2];
    for ((x, a), b) in x.as_chunks::<32>().0.iter().zip(h[0].as_chunks::<32>().0).zip(h[1].as_chunks::<32>().0) {
        for i in 0..4 {
            // SAFETY: four times eight floats are in each piece.
            unsafe {
                let v = _mm256_loadu_ps(x.as_ptr().add(8 * i));
                s[0][i] = _mm256_fmadd_ps(v, _mm256_loadu_ps(a.as_ptr().add(8 * i)), s[0][i]);
                s[1][i] = _mm256_fmadd_ps(v, _mm256_loadu_ps(b.as_ptr().add(8 * i)), s[1][i]);
            }
        }
    }
    s.map(|s| {
        let v = _mm256_add_ps(_mm256_add_ps(s[0], s[1]), _mm256_add_ps(s[2], s[3]));
        let v = _mm_add_ps(_mm256_castps256_ps128(v), _mm256_extractf128_ps::<1>(v));
        let v = _mm_add_ps(v, _mm_movehl_ps(v, v));
        _mm_cvtss_f32(_mm_add_ss(v, _mm_movehdup_ps(v)))
    })
}

/// Adds `x` times `h` to `sum`, number by number.
#[target_feature(enable = "avx2,fma")]
#[inline]
fn add_product_fast(sum: &mut Spectrum, x: &Spectrum, h: &Spectrum) {
    const WHOLE: usize = SPECTRUM & !3;
    for i in (0..WHOLE).step_by(4) {
        // SAFETY: four complex numbers from `i` on are in each spectrum, and each is two floats side by side.
        unsafe {
            let at = sum.as_mut_ptr().add(i).cast::<f32>();
            let (x, h) = (_mm256_loadu_ps(x.as_ptr().add(i).cast()), _mm256_loadu_ps(h.as_ptr().add(i).cast()));
            let (re, im) = (_mm256_moveldup_ps(h), _mm256_movehdup_ps(h));
            // The sign of the real part is turned afterwards by the subtraction in `fmaddsub`.
            let turned = _mm256_mul_ps(_mm256_permute_ps::<0b10_11_00_01>(x), im);
            _mm256_storeu_ps(at, _mm256_add_ps(_mm256_loadu_ps(at), _mm256_fmaddsub_ps(x, re, turned)));
        }
    }
    for i in WHOLE..SPECTRUM {
        sum[i] += x[i] * h[i];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::{colour, decay, loudness, range, sides, smooth, spectrum};

    fn noise(n: usize) -> Vec<[f32; CHANNELS]> {
        let mut s = 1u32;
        (0..n)
            .map(|_| {
                std::array::from_fn(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    s as f32 / u32::MAX as f32 - 0.5
                })
            })
            .collect()
    }

    fn run(s: &mut Surround, x: &[[f32; CHANNELS]], sizes: &[usize]) -> Vec<[f32; 2]> {
        let mut y = vec![[0f32; 2]; x.len()];
        let (mut at, mut i) = (0, 0);
        while at < x.len() {
            let n = sizes[i % sizes.len()].min(x.len() - at);
            s.process(&x[at..at + n], &mut y[at..at + n]);
            at += n;
            i += 1;
        }
        y
    }

    /// How much later the right ear hears it, in microseconds, from 300 to `top` Hz
    fn delay(h: &[Vec<f64>; 2], top: f64) -> f64 {
        use realfft::num_complex::Complex64;
        let f = h.each_ref().map(|h| spectrum(h));
        let bins = 2.0 * (f[0].len() - 1) as f64;
        let bin = |hz: f64| (hz * bins / RATE) as usize;
        let cross: Vec<(f64, Complex64)> = (bin(300.0)..bin(top))
            .map(|b| (-std::f64::consts::TAU * b as f64 / bins, f[0][b] * f[1][b].conj()))
            .collect();
        let at = |t: f64| cross.iter().map(|(w, c)| (c * Complex64::from_polar(1.0, w * t)).re).sum::<f64>();
        let best = (-1000..=1000).map(|i| i as f64 / 20.0).max_by(|a, b| at(*a).total_cmp(&at(*b)));
        best.unwrap() / RATE * 1e6
    }

    /// The speakers without a room as they were before `Head::align`, with the measured delay at all frequencies
    fn unaligned(s: &Settings) -> Vec<[Vec<f64>; 2]> {
        let head = listener(s).unwrap();
        let mut front = head.clone();
        front.part(30.0, 2.9);
        front.colour(&front.agreement(30.0), -MIDDLE);
        let mut all = responses(&Settings { room: None, ..s.clone() }).unwrap();
        for (c, h) in all.iter_mut().enumerate().filter(|(c, _)| *c != LFE) {
            for (o, p) in h.iter_mut().zip(if c < 2 { &front } else { &head }.paths(s.angles[c])) {
                o.fill(0.0);
                add_delayed(o, &p.filter, START + p.delay, 1.0);
            }
        }
        all
    }

    /// Mean of `f` over all heads, for the speakers now and before `Head::align`
    fn heads<const N: usize>(f: impl Fn(&[[Vec<f64>; 2]], &[[Vec<f64>; 2]]) -> [f64; N]) -> ([f64; N], [f64; N]) {
        let mut mean = ([0.0; N], [0.0; N]);
        for head in crate::head::names() {
            let s = Settings {
                head,
                room: None,
                ..Settings::default()
            };
            let (new, old) = (responses(&s).unwrap(), unaligned(&s));
            mean.0.iter_mut().zip(f(&new, &old)).for_each(|(m, x)| *m += x / 20.0);
            mean.1.iter_mut().zip(f(&old, &old)).for_each(|(m, x)| *m += x / 20.0);
        }
        mean
    }

    /// Deviation from its own mean in dB, 300 Hz to 12 kHz
    fn uneven(level: &[f64]) -> f64 {
        let x = &level[19..84];
        let mean = x.iter().sum::<f64>() / x.len() as f64;
        (x.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// The same sound on two speakers against unrelated sound on them, in dB for both ears together
    fn between(h: &[[Vec<f64>; 2]], a: usize, b: usize) -> Vec<f64> {
        let f = [a, b].map(|c| h[c].each_ref().map(|h| spectrum(h)));
        let same = smooth(|k| (0..2).map(|e| (f[0][e][k] + f[1][e][k]).norm_sqr()).sum());
        let other = smooth(|k| f.iter().flatten().map(|f| f[k].norm_sqr()).sum());
        same.iter().zip(other).map(|(s, o)| s - o).collect()
    }

    #[test]
    fn sounds_between_speakers_do_not_cancel_out() {
        // Front left and centre, front and side, side and back, both fronts, both backs
        for (what, a, b) in [("15", 0, 2), ("60", 0, 6), ("120", 6, 4), ("front", 0, 1), ("back", 4, 5)] {
            let (new, old) = heads(|h, _| {
                let x = between(h, a, b);
                [uneven(&x), range(&x[19..84]).0]
            });
            println!("{what}: {:.2} dB rms, deepest {:.1}; before {:.2}, {:.1}", new[0], new[1], old[0], old[1]);
            assert!(new[0] < 1.3 && new[1] > -1.5, "{what}: {new:?}");
            assert!(new[0] < old[0] && new[1] > old[1], "{what}: {new:?} was {old:?}");
        }
    }

    #[test]
    fn single_speakers_keep_their_time_and_level() {
        for (c, angle) in [(0, 30), (6, 90), (4, 150)] {
            let (mut late, mut most, mut higher) = (0f64, 0f64, 0f64);
            for head in crate::head::names() {
                let s = Settings {
                    head,
                    room: None,
                    ..Settings::default()
                };
                let (h, old) = (&responses(&s).unwrap()[c], &unaligned(&s)[c]);
                let apart = |top: f64| (delay(h, top) - delay(old, top)).abs();
                late = late.max(apart(1000.0));
                higher = higher.max(apart(1500.0));
                let off: Vec<f64> = sides(h).iter().zip(sides(old)).map(|(a, b)| (a - b).abs()).collect();
                most = most.max(range(&off).1);
            }
            println!("{angle} degrees, worst head: {late:.0} us up to 1 kHz, {higher:.0} us up to 1.5 kHz, {most:.2} dB between the ears");
            assert!(late < 5.0 && higher < 80.0 && most < 0.7, "{angle} degrees");
        }
    }

    #[test]
    fn nothing_rings_ahead_of_the_sound() {
        // The near ear starts about 6 samples after `START`, so nothing at all can come more than 0.4 ms early.
        let early = |h: &[[Vec<f64>; 2]]| {
            let one = |h: &[Vec<f64>; 2]| h.iter().flat_map(|h| &h[..START as usize]).map(|x| x * x).sum::<f64>() / energy(h);
            10.0 * h.iter().map(one).fold(0.0, f64::max).log10()
        };
        let (new, old) = heads(|h, _| [early(h)]);
        println!("{new:.1?} dB in the first {START} samples, before {old:.1?}");
        assert!(new[0] < -20.0);
    }

    #[test]
    fn a_larger_head_has_more_time_between_the_ears() {
        let with = |size: f64| {
            responses(&Settings {
                size,
                room: None,
                ..Settings::default()
            })
            .unwrap()
        };
        let [small, same, large, huge] = [0.9, 1.0, 1.1, 5.0].map(with);
        for c in [0, 4, 6] {
            let [a, b] = [&small, &large].map(|h| delay(&h[c], 1000.0) / delay(&same[c], 1000.0));
            assert!((0.88..0.95).contains(&a) && (1.05..1.12).contains(&b), "channel {c}: {a} {b}");
        }
        assert_eq!(large, huge);
    }

    #[test]
    fn aligned_speakers_have_no_more_colour() {
        let (new, old) = heads(|h, _| {
            let c = colour(h);
            [
                uneven(&c.centre.concat()[..88]),
                uneven(&c.around),
                uneven(&c.middle[0]),
                uneven(&c.wide[0]),
            ]
        });
        println!("centre, around, middle, wide: {new:.2?}, before {old:.2?}");
        assert!(new[0] < 0.1 && new[1] < old[1] + 0.05 && new[2] < old[2] && new[3] < old[3]);
    }

    /// Every head, with the room as loud as in the presets that come with Sonar
    #[test]
    fn spatial_sound_has_no_colour_and_keeps_its_directions() {
        for head in crate::head::names() {
            let s = Settings {
                head: head.clone(),
                room: Some(-6.0),
                ..Settings::default()
            };
            let h = responses(&s).unwrap();
            let c = colour(&h);
            let within = |x: &[Vec<f64>; 2], most: f64, what: &str| {
                let (low, high) = range(&x.concat());
                assert!(low > -most && high < most, "{head}, {what}: {low} to {high} dB");
                let apart = x[0].iter().zip(&x[1]).map(|(l, r)| (l - r).abs()).fold(0.0, f64::max);
                assert!(apart < 0.6, "{head}, {what}: the ears differ by {apart} dB");
            };
            // Both of these cannot be flat at once.
            within(&c.middle, 2.8, "middle");
            within(&c.wide, 2.0, "wide");
            within(&c.centre, 1.0, "centre");
            // Times and levels between the ears are those of the measured head, but for the room and the first 1.8 kHz.
            let mut raw = Head::load(&head).unwrap();
            raw.mirror();
            for (c, angle, most) in [(0, 30.0, 35.0), (4, 150.0, 15.0), (6, 90.0, 10.0)] {
                let mut want = [vec![0.0; LENGTH], vec![0.0; LENGTH]];
                for (o, p) in want.iter_mut().zip(raw.paths(angle)) {
                    add_delayed(o, &p.filter, START + p.delay, 1.0);
                }
                let (got, real) = (delay(&h[c], 1000.0), delay(&want, 1000.0));
                assert!((got - real).abs() < most, "{head}, {angle} degrees: {got} us, measured {real} us");
                let off = sides(&h[c]).iter().zip(sides(&want)).map(|(a, b)| (a - b).abs()).sum::<f64>() / 88.0;
                assert!(off < 2.0, "{head}, {angle} degrees: ears differ by {off} dB more or less than measured");
            }
            let room = decay(&h[0][0], 600);
            assert!((0.1..0.2).contains(&room), "{head}: {room} s");
        }
    }

    #[test]
    fn plain_stereo_comes_through_as_it_is() {
        let s = Settings {
            head: "H8".into(),
            ..Settings::default()
        };
        let [l, r] = stereo(&Settings { room: None, ..s.clone() }).unwrap();
        for (h, own) in [(&l, 0), (&r, 1)] {
            let sound: Vec<&f64> = h[own].iter().filter(|x| **x != 0.0).collect();
            assert_eq!(sound, [&1.0]);
            assert!(h[1 - own].iter().all(|x| *x == 0.0));
        }
        // With the room at its normal level there is hardly any colour.
        let mut h = responses(&s).unwrap();
        h.splice(..2, stereo(&s).unwrap());
        let c = colour(&h);
        for x in c.middle.iter().chain(&c.wide) {
            let (low, high) = range(x);
            assert!(low > -1.2 && high < 1.2, "{low} to {high} dB");
            assert!(loudness(x).abs() < 0.3);
        }
        assert!(stereo(&Settings { speakers: true, ..s.clone() }).is_none());
        let mut behind = s;
        behind.angles[..2].copy_from_slice(&[110.0, -110.0]);
        assert!(stereo(&behind).is_none());
    }

    #[test]
    fn stereo_turns_into_surround_and_back_without_a_click() {
        let f = Arc::new(Filters::new(&Settings::default()).unwrap());
        let seconds = 8;
        let play = |back: bool| -> Vec<[f32; 2]> {
            let x: Vec<[f32; CHANNELS]> = (0..seconds * 48000)
                .map(|i| {
                    // A pause of 3.5 s
                    let on = !(144000..312000).contains(&i);
                    let v = if on { (i as f32 * 0.05).sin() * 0.2 } else { 0.0 };
                    let mut x = [v, v, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                    if back && (48000..96000).contains(&i) {
                        // Only just loud enough to count, so that all that changes is the front
                        x[4] = 4e-5;
                    }
                    x
                })
                .collect();
            run(&mut Surround::new(f.clone()), &x, &[480])
        };
        let (plain, both) = (play(false), play(true));
        let step = |y: &[[f32; 2]]| y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        let playing = 4800..140000;
        assert!(
            step(&both[playing.clone()]) < step(&plain[playing.clone()]) * 1.3,
            "{} {}",
            step(&both[playing.clone()]),
            step(&plain[playing])
        );
        assert_eq!(plain[..48000], both[..48000]);
        let different = |r: std::ops::Range<usize>| r.map(|i| (plain[i][0] - both[i][0]).abs()).fold(0f32, f32::max);
        assert!(different(60000..70000) > 1e-3, "it never became surround");
        assert_eq!(plain[312000..], both[312000..], "a pause makes it stereo again");
    }

    #[test]
    fn the_front_keeps_its_sound_when_the_other_channels_pause() {
        let f = Arc::new(Filters::new(&Settings::default()).unwrap());
        let mut x = noise(12 * 48000);
        for (i, x) in x.iter_mut().enumerate() {
            x[2..].fill(0.0);
            x[4] = if i % 2 == 0 { 4e-5 } else { -4e-5 };
        }
        let always = run(&mut Surround::new(f.clone()), &x, &[480]);
        // Surround for the first second only, then ten more of the front alone
        x[48000..].iter_mut().for_each(|x| x[4] = 0.0);
        let once = run(&mut Surround::new(f), &x, &[480]);
        let most = always.iter().zip(&once).map(|(a, b)| (a[0] - b[0]).abs()).fold(0f32, f32::max);
        assert!(most < 1e-4, "the front changed by {most}");
    }

    #[test]
    #[ignore = "speed"]
    fn speed() {
        let f = Arc::new(Filters::new(&Settings::default()).unwrap());
        for channels in [2, CHANNELS] {
            let mut x = noise(480);
            x.iter_mut().for_each(|x| x[channels..].fill(0.0));
            let (mut s, mut y) = (Surround::new(f.clone()), vec![[0f32; 2]; 480]);
            let mut each: Vec<f64> = (0..10000)
                .map(|_| {
                    let t = std::time::Instant::now();
                    s.process(&x, &mut y);
                    t.elapsed().as_secs_f64() * 1e6
                })
                .collect();
            each.sort_by(f64::total_cmp);
            println!("{channels} channels: {:.1} us for 10 ms", each[5000]);
        }
        let t = std::time::Instant::now();
        std::hint::black_box(Filters::new(&Settings::default()));
        println!("filters: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }

    #[test]
    fn matches_plain_convolution_for_any_buffer_size() {
        let h = responses(&Settings::default()).unwrap();
        let f = Arc::new(Filters::from_responses(&h));
        let x = noise(9000);
        let a = run(&mut Surround::new(f.clone()), &x, &[480]);
        let b = run(&mut Surround::new(f), &x, &[1, 7, 300, 256, 511, 64]);
        for n in [0, 1, 255, 256, 257, 4095, 5000, 8999] {
            for e in 0..2 {
                let want: f64 = (0..CHANNELS)
                    .map(|c| (0..=n.min(LENGTH - 1)).map(|k| h[c][e][k] * x[n - k][c] as f64).sum::<f64>())
                    .sum();
                assert!((a[n][e] as f64 - want).abs() < 2e-5, "frame {n}: {} should be {want}", a[n][e]);
                assert!((a[n][e] - b[n][e]).abs() < 1e-5, "frame {n} depends on the buffer size");
            }
        }
    }

    #[test]
    fn silent_channels_come_and_go_without_a_trace() {
        let h = responses(&Settings::default()).unwrap();
        let mut x = noise(30000);
        for (i, f) in x.iter_mut().enumerate() {
            for (c, v) in f.iter_mut().enumerate() {
                // Each channel plays in its own stretch, with gaps longer and shorter than the filters
                if !(c * 1500..c * 1500 + 3000).contains(&(i % 15000)) {
                    *v = 0.0;
                }
            }
        }
        let y = run(&mut Surround::new(Arc::new(Filters::from_responses(&h))), &x, &[480]);
        for n in (0..30000).step_by(611) {
            let want: f64 = (0..CHANNELS)
                .map(|c| (0..=n.min(LENGTH - 1)).map(|k| h[c][0][k] * x[n - k][c] as f64).sum::<f64>())
                .sum();
            assert!((y[n][0] as f64 - want).abs() < 2e-5, "frame {n}: {} should be {want}", y[n][0]);
        }
    }

    #[test]
    fn sound_starts_within_a_millisecond() {
        let h = responses(&Settings::default()).unwrap();
        for c in (0..CHANNELS).filter(|c| *c != LFE) {
            let near = if energy([&h[c][0]]) > energy([&h[c][1]]) { &h[c][0] } else { &h[c][1] };
            let peak = near.iter().fold(0f64, |m, x| m.max(x.abs()));
            let first = near.iter().position(|x| x.abs() > peak * 0.1).unwrap();
            assert!(first < 48, "channel {c} starts at sample {first}");
        }
    }

    #[test]
    fn a_change_fades_without_a_click_and_ends_on_the_new_filters() {
        let old = Arc::new(Filters::new(&Settings::default()).unwrap());
        let new = Arc::new(
            Filters::new(&Settings {
                head: "H5".into(),
                room: None,
                ..Default::default()
            })
            .unwrap(),
        );
        let tone: Vec<[f32; CHANNELS]> = (0..24000).map(|i| [(i as f32 * 0.02).sin() * 0.2; CHANNELS]).collect();
        let biggest = |y: &[[f32; 2]]| y.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0f32, f32::max);
        let (a, b) = (
            run(&mut Surround::new(old.clone()), &tone, &[480]),
            run(&mut Surround::new(new.clone()), &tone, &[480]),
        );
        let mut s = Surround::new(old);
        let mut y = run(&mut s, &tone[..14400], &[480]);
        s.set(new);
        y.extend(run(&mut s, &tone[14400..], &[480]));
        assert!(biggest(&y[14300..]) < biggest(&a[14300..]).max(biggest(&b[14300..])) * 1.2);
        for i in 22000..24000 {
            assert!((y[i][0] - b[i][0]).abs() < 1e-5);
        }
    }

    #[test]
    fn stereo_keeps_its_loudness_and_sides_mirror() {
        let h = responses(&Settings::default()).unwrap();
        let c = colour(&h);
        for level in c.wide.iter().chain(&c.middle).chain(&c.centre) {
            // The same sound on both front speakers adds up in the treble as well, which makes it 1.3 dB louder than unrelated
            // sound. Half of that goes to each side.
            assert!(loudness(level).abs() < 0.8, "{} dB louder", loudness(level));
        }
        assert!(energy([&h[6][0]]) > energy([&h[6][1]]) * 10.0); // side left is on the left
        assert!(energy([&h[5][1]]) > energy([&h[5][0]]) * 2.0); // back right is on the right
    }
}
