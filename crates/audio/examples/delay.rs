//! How long sound takes from the real microphone to an app that records "SteelSeries Sonar - Microphone".
//! Records both at the same time and compares when the same sound arrives. Only reads. The sound stays in memory and is
//! never saved or played, only delays are printed.
//!
//! delay.exe <seconds> <part of the name of the real microphone> [off | gate | plain | ai | all | echo] [raw] [slider]
//! Without the last argument it measures what is there, for example Sonar. With it, our own path runs too. While Sonar
//! `slider` also mutes the microphone after 2 s and turns it down to a half after 4 s, for a second each, and prints how
//! loud it is for the app. While Sonar
//! runs, both are heard and both delays are printed. Not possible while an app uses the virtual microphone.
use realfft::{num_complex::Complex32, RealFftPlanner};
use rustysteel_audio::{
    device,
    mic::{self, Mic},
};
use rustysteel_dsp::{
    chain,
    voice::{Gate, Plan, Settings},
};
use std::time::{Duration, Instant};
use windows::Win32::{Devices::FunctionDiscovery::PKEY_Device_FriendlyName, Media::Audio::*, System::Com::*};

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
        let ours = match std::env::args().nth(3) {
            Some(effects) => {
                let app_end = device::inputs()?
                    .into_iter()
                    .find(|d| d.name == mic::name() && d.is_virtual())
                    .map(|d| d.id);
                if app_end.is_some_and(|id| device::sessions(&id).is_ok_and(|s| s.iter().any(|(_, active)| *active))) {
                    println!("an app is using the virtual microphone");
                    return Ok(());
                }
                let all = effects == "all";
                let settings = Settings {
                    clean: (all || effects == "ai").then_some(0.0),
                    steady: if effects == "plain" { 0.5 } else { 0.0 },
                    knock: 0.0,
                    gate: if all || effects == "gate" { Gate::At(-200.0) } else { Gate::Off },
                    stabilise: if all { 0.5 } else { 0.0 },
                };
                Some(Plan {
                    settings,
                    bands: chain::Plan::default().bands,
                    gain: 1.0,
                    echo: effects == "echo",
                    changer: None,
                    polish: rustysteel_dsp::polish::Settings::OFF,
                    studio: None,
                })
            }
            None => None,
        };
        let mut tracks = vec![];
        let real = std::env::args().nth(2).expect("part of the name of a microphone");
        for name in [real.as_str(), &mic::name()] {
            let list = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..list.GetCount()? {
                let d = list.Item(i)?;
                if !d
                    .OpenPropertyStore(STGM_READ)?
                    .GetValue(&PKEY_Device_FriendlyName)?
                    .to_string()
                    .contains(name)
                {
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
        let mut mic = None;
        let wire = device::list()?.into_iter().find(|d| d.name == mic::name()).map(|d| d.id);
        let slider = wire.filter(|_| std::env::args().any(|a| a == "slider"));
        let before = slider.as_ref().map(|id| device::volume(id)).transpose()?;
        let mut step = 0;
        while start.elapsed().as_secs_f64() < seconds {
            // After the app, as in real life. The driver adds 25 ms more when its other end is already running.
            if let Some(plan) = ours.clone().filter(|_| mic.is_none() && start.elapsed().as_secs_f64() > 0.3) {
                let m = Mic::start(plan, Default::default(), Default::default());
                m.raw(std::env::args().any(|a| a == "raw"));
                m.run_beside_sonar();
                mic = Some(m);
            }
            if let (Some(id), Some((at, _, muted))) = (&slider, before) {
                let now = (start.elapsed().as_secs_f64() as i32).min(5);
                if now != std::mem::replace(&mut step, now) {
                    device::set_mute(id, now == 2 || muted)?;
                    device::set_volume(id, if now == 4 { 0.5 } else { at })?;
                }
            }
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
        if slider.is_some() {
            for (i, x) in app.sound.chunks(RATE / 4).enumerate() {
                let power = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;
                print!("{}: {:.0} dB  ", i as f32 / 4.0, 10.0 * power.log10());
            }
            println!();
        }
        compare(real, app);
        if let Some(m) = mic {
            println!("{:?}, loudest sample out {}", m.stats(), m.peak());
        }
    }
    Ok(())
}

/// When sample number `i` arrived: on the straight line through all arrivals, so that single late reads do not matter.
fn line(t: &Track) -> impl Fn(f64) -> f64 {
    let half = t.arrivals.len() / 2;
    // The earliest arrivals count, late ones only say that this program was busy.
    let base = |a: &[(f64, usize)]| a.iter().map(|(s, n)| s - *n as f64 / RATE as f64).fold(f64::MAX, f64::min);
    let (a, b) = (base(&t.arrivals[half / 4..half]), base(&t.arrivals[half..]));
    println!(
        "{} packets, {} samples, start drifts by {:.2} ms",
        t.arrivals.len(),
        t.sound.len(),
        (b - a) * 1e3
    );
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
    let mut from = 3 * RATE;
    while from + size + RATE < real.sound.len().min(app.sound.len()) {
        let spectrum = |x: &[f32]| {
            let mut t: Vec<f32> = x
                .iter()
                .enumerate()
                .map(|(i, v)| v * (std::f32::consts::PI * i as f32 / size as f32).sin())
                .collect();
            t.resize(N, 0.0);
            let mut f = forward.make_output_vec();
            forward.process(&mut t, &mut f).expect("lengths fit");
            f
        };
        let (a, b) = (spectrum(&real.sound[from..from + size]), spectrum(&app.sound[from..from + size]));
        let bands: Vec<String> = [63, 125, 250, 500, 1000, 2000, 4000, 8000, 14000]
            .iter()
            .map(|f| {
                let r = f * 5 / 7 * N / RATE..f * 7 / 5 * N / RATE;
                let p = |x: &[Complex32]| 10.0 * x[r.clone()].iter().map(|c| c.norm_sqr()).sum::<f32>().log10();
                format!("{:.1}", p(&b) - p(&a))
            })
            .collect();
        println!("louder by octave: {}", bands.join(" "));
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
        // The three clearest delays, at least 2 ms apart. Two of them can be real, the third shows what chance does.
        let mut found: Vec<usize> = vec![];
        for _ in 0..3 {
            let far = |l: &usize| found.iter().all(|f| f.abs_diff(*l) > 96);
            let best = (0..RATE / 2).filter(far).max_by(|a, b| t[*a].abs().total_cmp(&t[*b].abs()));
            found.push(best.unwrap_or_default());
        }
        let level = real.sound[from..from + size].iter().map(|v| v * v).sum::<f32>() / size as f32;
        print!("at {:.1} s, room at {:.0} dB:", from as f64 / RATE as f64, 10.0 * level.log10());
        for lag in &found {
            let late = (at_app((from + lag) as f64) - at_real(from as f64)) * 1e3;
            print!("  {late:.2} ms ({:.1})", t[*lag].abs() / t[found[2]].abs());
        }
        println!();
        from += step;
    }
}
