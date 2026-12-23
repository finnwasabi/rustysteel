//! The short sound for a saved clip, made here because a sound of Windows cannot be played more quietly.
use std::sync::{Mutex, PoisonError};
use windows::{
    core::PCWSTR,
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
};

const RATE: u32 = 48_000;
/// Loudest sample at full volume
const PEAK: f32 = 0.35;

/// Two notes, upwards for a saved clip and downwards for a failure, as a WAV file
fn wave(good: bool, volume: f32) -> Vec<u8> {
    let notes = if good { [659.3, 987.8] } else { [440.0, 293.7] };
    let (step, length) = (RATE as usize / 11, RATE as usize / 3);
    let sample = |i: usize| {
        let note = |n: usize, start: usize| {
            let t = i.checked_sub(start).map_or(0.0, |d| d as f32 / RATE as f32);
            let fade = (t * 250.0).min(1.0) * (-t * 16.0).exp() * (((length - i) as f32) / 1500.0).min(1.0);
            (t * notes[n] * std::f32::consts::TAU).sin() * fade
        };
        ((note(0, 0) + note(1, step)) / 1.5 * PEAK * volume.clamp(0.0, 1.0) * 32767.0) as i16
    };
    let size = length as u32 * 2;
    let mut w = Vec::with_capacity(44 + size as usize);
    w.extend(b"RIFF");
    w.extend((36 + size).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend([1u16, 1].map(u16::to_le_bytes).concat()); // PCM, one channel
    w.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    w.extend([2u16, 16].map(u16::to_le_bytes).concat());
    w.extend(b"data");
    w.extend(size.to_le_bytes());
    w.extend((0..length).flat_map(|i| sample(i).to_le_bytes()));
    w
}

pub fn play(good: bool, volume: f32) {
    static PLAYING: Mutex<Vec<u8>> = Mutex::new(vec![]);
    if volume <= 0.0 {
        return;
    }
    let mut playing = PLAYING.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the sound is read from memory while it plays. It is stopped before that memory is replaced, and the static keeps it.
    unsafe {
        let _ = PlaySoundW(PCWSTR::null(), None, SND_ASYNC);
        *playing = wave(good, volume);
        let _ = PlaySoundW(PCWSTR(playing.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_volume_and_ends_softly() {
        let peak = |volume| {
            let w = wave(true, volume);
            assert_eq!(w.len() - 44, u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize);
            let s: Vec<i16> = w[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            assert!(s[0] == 0 && s.last().unwrap().abs() < 20);
            s.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32
        };
        let full = peak(1.0);
        assert!(full > 6000.0 && full < 16000.0, "{full}");
        assert!((peak(0.5) / full - 0.5).abs() < 0.01);
    }
}
