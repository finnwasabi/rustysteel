//! How long sound takes from the real microphone to an app that records "SteelSeries Sonar - Microphone".
//! Records both at the same time and compares when the same sound arrives. Only reads. The sound stays in memory and is
//! never saved or played, only delays are printed.
use realfft::{num_complex::Complex32, RealFftPlanner};
use std::time::{Duration, Instant};
use windows::{
    Win32::{Devices::FunctionDiscovery::PKEY_Device_FriendlyName, Media::Audio::*, System::Com::*},
};

const RATE: usize = 48_000;

struct Track {
    client: IAudioClient,
    packets: IAudioCaptureClient,
    channels: usize,
    /// First channel, and for each packet the moment it arrived and the number of samples before it
    sound: Vec<f32>,
    arrivals: Vec<(f64, usize)>,
}

fn main() -> windows::core::Result<()> {
    let seconds = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20.0);
    // SAFETY: a measuring tool on one thread; buffers are used only between get and release, in the format of the client.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        for (flow, what) in [(eRender, "plays"), (eCapture, "records")] {
            let list = all.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let d = list.Item(i)?;
                let c: IAudioClient3 = d.Activate(CLSCTX_ALL, None)?;
                let f = c.GetMixFormat()?;
                let (mut usual, mut unit, mut least, mut most) = (0, 0, 0, 0);
                let ok = c.GetSharedModeEnginePeriod(f, &mut usual, &mut unit, &mut least, &mut most).is_ok();
                let mut latency = 0;
                let _ = c.GetDevicePeriod(Some(&mut latency), None);
                println!(
                    "{what} {:?}: {} Hz, {} channels, period {least} to {most} frames, usually {usual} ({ok}, {latency})",
                    d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string(),
                    { (*f).nSamplesPerSec },
                    { (*f).nChannels },
                );
                CoTaskMemFree(Some(f.cast()));
            }
        }
        let mut tracks = vec![];
        let real = std::env::args().nth(2).unwrap_or_else(|| "Microphone".into());
        for name in [real.as_str(), "SteelSeries Sonar - Microphone"] {
            let list = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let d = list.Item(i)?;
                if !d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string().contains(name) {
                    continue;
                }
                let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
                let f = client.GetMixFormat()?;
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, f, None)?;
                tracks.push(Track {
                    packets: client.GetService()?,
                    client,
                    channels: (*f).nChannels as usize,
                    sound: vec![],
                    arrivals: vec![],
                });
                CoTaskMemFree(Some(f.cast()));
                break;
            }
        }
        let [real, app] = &mut tracks[..] else {
            println!("not both microphones are there");
            return Ok(());
        };
        let start = Instant::now();
        real.client.Start()?;
        app.client.Start()?;
        while start.elapsed().as_secs_f64() < seconds {
            for t in [&mut *real, &mut *app] {
                while t.packets.GetNextPacketSize()? > 0 {
                    let (mut p, mut n, mut flags) = (std::ptr::null_mut(), 0, 0);
                    t.packets.GetBuffer(&mut p, &mut n, &mut flags, None, None)?;
                    t.arrivals.push((start.elapsed().as_secs_f64(), t.sound.len()));
                    let x = std::slice::from_raw_parts(p as *const f32, n as usize * t.channels);
                    let quiet = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    t.sound.extend(x.chunks_exact(t.channels).map(|v| if quiet { 0.0 } else { v[0] }));
                    t.packets.ReleaseBuffer(n)?;
                }
            }
            std::thread::sleep(Duration::from_micros(500));
        }
        compare(real, app);
    }
    Ok(())
}

/// When sample number `i` arrived: on the straight line through all arrivals, so that single late reads do not matter.
fn line(t: &Track) -> impl Fn(f64) -> f64 {
    let half = t.arrivals.len() / 2;
    // The earliest arrivals count, late ones only say that this program was busy.
    let base = |a: &[(f64, usize)]| {
        a.iter().map(|(s, n)| s - *n as f64 / RATE as f64).fold(f64::MAX, f64::min)
    };
    let (a, b) = (base(&t.arrivals[half / 4..half]), base(&t.arrivals[half..]));
    println!("{} packets, {} samples, start drifts by {:.2} ms", t.arrivals.len(), t.sound.len(), (b - a) * 1e3);
    let mid = (a + b) / 2.0;
    move |i| mid + i / RATE as f64
}

fn compare(real: &Track, app: &Track) {
    const N: usize = 1 << 17;
    let (at_real, at_app) = (line(real), line(app));
    let mut planner = RealFftPlanner::<f32>::new();
    let (forward, back) = (planner.plan_fft_forward(N), planner.plan_fft_inverse(N));
    let size = N / 2;
    let step = size / 2;
    let mut from = RATE;
    while from + size + RATE < real.sound.len().min(app.sound.len()) {
        let spectrum = |x: &[f32]| {
            let mut t: Vec<f32> = x.iter().enumerate().map(|(i, v)| v * (std::f32::consts::PI * i as f32 / size as f32).sin()).collect();
            t.resize(N, 0.0);
            let mut f = forward.make_output_vec();
            forward.process(&mut t, &mut f).expect("lengths fit");
            f
        };
        let (a, b) = (spectrum(&real.sound[from..from + size]), spectrum(&app.sound[from..from + size]));
        let mut f: Vec<Complex32> = a.iter().zip(&b).map(|(a, b)| b * a.conj()).map(|c| c / (c.norm() + 1e-20)).collect();
        // From 200 Hz to 7 kHz, where voices and most other sounds are
        for (i, c) in f.iter_mut().enumerate() {
            let hertz = i * RATE / N;
            if !(200..7000).contains(&hertz) {
                *c = Complex32::ZERO;
            }
        }
        let mut t = back.make_output_vec();
        back.process(&mut f, &mut t).expect("lengths fit");
        let (mut best, mut at) = (0.0, 0);
        for lag in 0..RATE / 2 {
            if t[lag].abs() > best {
                (best, at) = (t[lag].abs(), lag);
            }
        }
        let second = (0..RATE / 2).filter(|l| l.abs_diff(at) > 48).map(|l| t[l].abs()).fold(0.0, f32::max);
        let level = real.sound[from..from + size].iter().map(|v| v * v).sum::<f32>() / size as f32;
        println!(
            "at {:.1} s: {:.2} ms later, {:.1} times clearer than any other delay, room at {:.0} dB",
            from as f64 / RATE as f64,
            (at_app((from + at) as f64) - at_real(from as f64)) * 1e3,
            best / second,
            10.0 * level.log10()
        );
        from += step;
    }
}
