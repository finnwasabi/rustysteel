//! A short burst of noise from one speaker after the other, to hear where surround puts them.
use crate::engine;
use std::{
    sync::atomic::{AtomicBool, Ordering::Relaxed},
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
/// Peak of the test, about 32 dB below full scale
pub const QUIET: f32 = 0.025;

/// Noise has every pitch, which the ear needs to tell front from back.
struct Tones {
    level: f32,
    seed: u32,
    at: usize,
    low: f32,
}

impl Tones {
    fn new(level: f32) -> Self {
        Self {
            level,
            seed: 1,
            at: 0,
            low: 0.0,
        }
    }

    /// The next frame, or `None` at the end.
    fn next(&mut self) -> Option<[f32; 8]> {
        let step = STEP.as_millis() as usize * RATE / 1000;
        let speaker = *ORDER.get(self.at / step)?;
        let t = (self.at % step) as f32 / RATE as f32;
        self.at += 1;
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let white = self.seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
        self.low += 0.3 * (white - self.low); // takes the hiss off
        let fade = (t / EDGE).min((SOUND - t) / EDGE).clamp(0.0, 1.0);
        let mut frame = [0.0; 8];
        frame[speaker] = self.low * fade * self.level;
        Some(frame)
    }
}

/// Plays into a virtual channel as a game would, so that everything on that channel applies. Returns at the end, or soon
/// after `stop` is set. COM must be ready on this thread.
pub fn play(id: &str, level: f32, stop: &AtomicBool) -> Result<()> {
    let client = engine::client(id)?;
    let mut tones = Tones::new(level);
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
        let mut t = Tones::new(QUIET);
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
