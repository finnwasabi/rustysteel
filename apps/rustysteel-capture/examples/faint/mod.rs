//! A sound that no ear can hear, but that a recording has to encode like any other.
use crate::clock::{self, SECOND};
use windows::{
    core::Result,
    Win32::{Media::Audio::*, System::Com::*},
};

const RATE: i64 = 48_000;

/// Noise of a few steps of 16 bits, and a louder tone for 50 ms at each full second after `start`
pub fn play(start: i64) -> Result<()> {
    // SAFETY: plain sound output on this thread. The buffer holds as many frames as were asked for.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let client: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: RATE as u32 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        let convert = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, convert, 100 * 10_000, 0, &format, None)?;
        let (render, watch): (IAudioRenderClient, IAudioClock) = (client.GetService()?, client.GetService()?);
        let size = client.GetBufferSize()?;
        let ticks = watch.GetFrequency()?;
        client.Start()?;
        let (mut written, mut seed) = (0i64, 1u32);
        loop {
            let room = size - client.GetCurrentPadding()?;
            let (mut at, mut then) = (0, 0);
            watch.GetPosition(&mut at, Some(&mut then))?;
            let played = (at as i128 * RATE as i128 / ticks as i128) as i64;
            let then = if then == 0 { clock::now() } else { then as i64 };
            let p = render.GetBuffer(room)?.cast::<[i16; 2]>();
            for i in 0..room as i64 {
                let heard = then - start + (written + i - played) * SECOND / RATE;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let mut v = (seed >> 24) as f32 / 64.0 - 2.0;
                let into = heard.rem_euclid(SECOND);
                if into < SECOND / 20 {
                    v += 60.0 * (into as f32 / SECOND as f32 * 1000.0 * std::f32::consts::TAU).sin();
                }
                *p.add(i as usize) = [v as i16; 2];
            }
            written += room as i64;
            render.ReleaseBuffer(room, 0)?;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
