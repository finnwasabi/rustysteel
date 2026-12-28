//! A short burst of noise from one speaker after the other, to hear where surround puts them.
use crate::engine;
use rustysteel_dsp::surround::{Filters, Settings, Surround};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};
use windows::{
    core::Result,
    Win32::Media::Audio::{IAudioRenderClient, AUDCLNT_SHAREMODE_SHARED},
};

const RATE: usize = 48_000;
/// Clockwise from the front left, as places in a 7.1 frame. The bass speaker has no direction.
pub const ORDER: [usize; 7] = [0, 2, 1, 7, 5, 4, 6];
/// From one speaker to the next
pub const STEP: Duration = Duration::from_millis(800);
const SOUND: f32 = 0.55;
const EDGE: f32 = 0.05;
/// The way round of `around`: it begins in front, where everybody knows how it should sound.
const CIRCLE: [usize; 7] = [2, 1, 7, 5, 4, 6, 0];
/// The same as `STEP` and `SOUND`, but quicker, because two of them are compared from memory
const QUICK: (Duration, f32) = (Duration::from_millis(450), 0.32);
/// Peak of the test, about 32 dB below full scale
pub const QUIET: f32 = 0.025;

/// Noise has every pitch, which the ear needs to tell front from back.
struct Tones {
    order: [usize; 7],
    step: Duration,
    sound: f32,
    level: f32,
    seed: u32,
    at: usize,
    low: f32,
}

impl Tones {
    fn new(order: [usize; 7], (step, sound): (Duration, f32), level: f32) -> Self {
        Self {
            order,
            step,
            sound,
            level,
            seed: 1,
            at: 0,
            low: 0.0,
        }
    }

    /// The next frame, or `None` at the end.
    fn next(&mut self) -> Option<[f32; 8]> {
        let step = self.step.as_millis() as usize * RATE / 1000;
        let speaker = *self.order.get(self.at / step)?;
        let t = (self.at % step) as f32 / RATE as f32;
        self.at += 1;
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let white = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        self.low += 0.3 * (white - self.low); // takes the hiss off
        let fade = (t / EDGE).min((self.sound - t) / EDGE).clamp(0.0, 1.0);
        let mut frame = [0.0; 8];
        frame[speaker] = self.low * fade * self.level;
        Some(frame)
    }
}

/// One quiet round about the listener through virtual surround with one of the measured heads, for headphones. All heads come
/// out equally loud, because the louder of two sounds always seems the better one. `None` when the head is unknown.
pub fn around(head: &str) -> Option<Vec<[i16; 2]>> {
    let filters = Filters::new(&Settings {
        head: head.into(),
        ..Settings::default()
    })?;
    let mut tones = Tones::new(CIRCLE, QUICK, QUIET);
    let mut frames: Vec<_> = std::iter::from_fn(|| tones.next()).collect();
    let power: f32 = frames.iter().flatten().map(|x| x * x).sum();
    frames.resize(frames.len() + RATE / 5, [0.0; 8]); // the room dies away
    let mut out = vec![[0f32; 2]; frames.len()];
    Surround::new(Arc::new(filters)).process(&frames, &mut out);
    let gain = (power / out.iter().flatten().map(|x| x * x).sum::<f32>()).sqrt() * i16::MAX as f32;
    Some(out.iter().map(|f| f.map(|x| (x * gain).round() as i16)).collect())
}

/// Plays into a virtual channel as a game would, so that everything on that channel applies. Returns at the end, or soon
/// after `stop` is set. COM must be ready on this thread.
pub fn play(id: &str, level: f32, stop: &AtomicBool) -> Result<()> {
    let client = engine::client(id)?;
    let mut tones = Tones::new(ORDER, (STEP, SOUND), level);
    // SAFETY: the format lives through the call. Each buffer has eight floats a frame and is not used after its release.
    unsafe {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, engine::CONVERT, 1_000_000, 0, &engine::format(8).Format, None)?;
        let size = client.GetBufferSize()?;
        let out: IAudioRenderClient = client.GetService()?;
        let mut left = size; // silence behind the last burst, so that it is heard to its end
        let mut started = false;
        while left > 0 && !stop.load(Relaxed) {
            let free = size - client.GetCurrentPadding()?;
            if free > 0 {
                let frames = std::slice::from_raw_parts_mut(out.GetBuffer(free)? as *mut [f32; 8], free as usize);
                for f in frames {
                    *f = tones.next().unwrap_or_else(|| {
                        left = left.saturating_sub(1);
                        [0.0; 8]
                    });
                }
                out.ReleaseBuffer(free, 0)?;
            }
            if !started {
                client.Start()?;
                started = true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device;

    #[test]
    fn one_speaker_at_a_time_and_quiet() {
        let mut t = Tones::new(ORDER, (STEP, SOUND), QUIET);
        let frames: Vec<_> = std::iter::from_fn(|| t.next()).collect();
        let step = frames.len() / ORDER.len();
        assert_eq!(step, RATE * 8 / 10);
        for (part, speaker) in frames.chunks(step).zip(ORDER) {
            for (c, heard) in (0..8).map(|c| (c, part.iter().map(|f| f[c].abs()).fold(0.0, f32::max))) {
                let right = if c == speaker {
                    heard > QUIET / 4.0 && heard <= QUIET
                } else {
                    heard == 0.0
                };
                assert!(right, "speaker {speaker}, channel {c}: {heard}");
            }
            // Starts and ends without a click
            assert!(part[0][speaker] == 0.0 && part[step - 1][speaker] == 0.0);
        }
    }

    #[test]
    fn every_head_is_equally_loud_and_goes_round_the_right_way() {
        let names = rustysteel_dsp::head::names();
        let all: Vec<_> = names.iter().map(|n| around(n).unwrap()).collect();
        let power = |s: &[[i16; 2]], ear: usize| s.iter().map(|f| (f[ear] as f64).powi(2)).sum::<f64>();
        let loud: Vec<_> = all.iter().map(|s| 10.0 * (power(s, 0) + power(s, 1)).log10()).collect();
        let step = QUICK.0.as_millis() as usize * RATE / 1000;
        for (name, (s, l)) in names.iter().zip(all.iter().zip(&loud)) {
            assert!((l - loud[0]).abs() < 0.1, "{name}: {l} dB, the first {} dB", loud[0]);
            assert!(s.iter().flatten().all(|x| x.unsigned_abs() < 6000), "{name} is loud");
            let side = |i: usize| 10.0 * (power(&s[i * step..][..step], 1) / power(&s[i * step..][..step], 0)).log10();
            assert!(
                side(0).abs() < 1.5 && side(2) > 3.0 && side(5) < -3.0,
                "{name}: {} {} {}",
                side(0),
                side(2),
                side(5)
            );
        }
        assert!(around("nobody").is_none());
    }

    /// Too quiet to hear, only shows that Windows takes it and that it ends.
    #[test]
    #[ignore = "needs Sonar on this machine"]
    fn plays_and_stops() {
        let _com = device::Com::new().unwrap();
        let id = device::list()
            .unwrap()
            .into_iter()
            .find(|d| d.is_virtual() && d.name.ends_with("Gaming"))
            .unwrap()
            .id;
        let start = std::time::Instant::now();
        play(&id, 0.0003, &AtomicBool::new(false)).unwrap();
        let took = start.elapsed();
        assert!((STEP * 7..STEP * 8).contains(&took), "{took:?}");
        let start = std::time::Instant::now();
        play(&id, 0.0003, &AtomicBool::new(true)).unwrap();
        assert!(start.elapsed() < STEP);
    }
}
