//! What Windows does to sound on its way into a channel with another sample rate and out again at 48 kHz.
//! `convert <endpoint id> [rate the program plays at]`: plays seven tones together, peak 0.001, for 3 s, and prints the
//! level of each and what else there is.
use rustysteel_audio::device::Com;
use windows::{
    core::{Result, GUID, HSTRING},
    Win32::{Media::Audio::*, System::Com::*},
};

const TONES: [f64; 7] = [100.0, 1000.0, 5000.0, 10000.0, 15000.0, 18000.0, 20000.0];
const EACH: f64 = 0.001 / 7.0;

fn client(id: &str, rate: u32, flags: u32) -> Result<IAudioClient> {
    let mut format = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: 2,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        dwChannelMask: 3,
        SubFormat: GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71),
        ..Default::default()
    };
    format.Samples.wValidBitsPerSample = 32;
    // SAFETY: plain COM calls, the format and the string live through them.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let c: IAudioClient = all.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)?;
        let flags = flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 5_000_000, 0, &format.Format, None)?;
        Ok(c)
    }
}

fn main() -> Result<()> {
    let _com = Com::new()?;
    let id = std::env::args().nth(1).expect("an endpoint id");
    let rate = std::env::args().nth(2).map_or(48_000, |r| r.parse().expect("a sample rate"));
    let (play, hear) = (client(&id, rate, 0)?, client(&id, 48_000, AUDCLNT_STREAMFLAGS_LOOPBACK)?);
    let mut heard: Vec<f64> = vec![];
    // SAFETY: buffers are used only between get and release, in the format of the client.
    unsafe {
        let (out, packets): (IAudioRenderClient, IAudioCaptureClient) = (play.GetService()?, hear.GetService()?);
        let mut n = 0u32;
        let mut fill = || -> Result<()> {
            let free = play.GetBufferSize()? - play.GetCurrentPadding()?;
            let b = std::slice::from_raw_parts_mut(out.GetBuffer(free)?.cast::<[f32; 2]>(), free as usize);
            for f in b {
                let t = n as f64 / rate as f64;
                let v: f64 = TONES.iter().map(|h| (std::f64::consts::TAU * h * t).sin() * EACH).sum();
                *f = [v as f32; 2];
                n += 1;
            }
            out.ReleaseBuffer(free, 0)
        };
        fill()?;
        hear.Start()?;
        play.Start()?;
        while heard.len() < 3 * 48_000 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            fill()?;
            while packets.GetNextPacketSize()? > 0 {
                let (mut p, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
                packets.GetBuffer(&mut p, &mut frames, &mut flags, None, None)?;
                let x = std::slice::from_raw_parts(p.cast::<[f32; 2]>(), frames as usize);
                heard.extend(x.iter().map(|x| x[0] as f64));
                packets.ReleaseBuffer(frames)?;
            }
        }
        play.Stop()?;
        hear.Stop()?;
    }
    // One second from the middle, so that every tone fits a whole number of times
    let mut x = heard[60_000..108_000].to_vec();
    for h in TONES {
        let w = std::f64::consts::TAU * h / 48_000.0;
        let sum = |f: fn(f64) -> f64| x.iter().enumerate().map(|(i, v)| v * f(w * i as f64)).sum::<f64>() / 24_000.0;
        let (s, c) = (sum(f64::sin), sum(f64::cos));
        println!("{h} Hz: {:.3} dB", 20.0 * (s.hypot(c) / EACH).log10());
        x.iter_mut()
            .enumerate()
            .for_each(|(i, v)| *v -= s * (w * i as f64).sin() + c * (w * i as f64).cos());
    }
    let rest = (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt();
    println!("the rest: {:.1} dB against one tone", 20.0 * (rest * 2f64.sqrt() / EACH).log10());
    Ok(())
}
