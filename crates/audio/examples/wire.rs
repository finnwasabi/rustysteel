//! Checks that what is played into the render end of the virtual microphone comes out of its capture end.
//! Plays noise with a peak of 0.0004, which nobody hears, and looks for it by correlation. Nothing is stored.
use std::time::{Duration, Instant};
use windows::{
    core::Interface,
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{Endpoints::*, *},
        System::Com::*,
    },
};

fn main() -> windows::core::Result<()> {
    // SAFETY: a measuring tool on one thread; buffers are used only between get and release, in the format asked for.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mut mic = [None, None];
        for (n, flow) in [eRender, eCapture].into_iter().enumerate() {
            let all = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..all.GetCount()? {
                let d = all.Item(i)?;
                let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                let v: IAudioEndpointVolume = d.Activate(CLSCTX_ALL, None)?;
                let m: IAudioMeterInformation = d.Activate(CLSCTX_ALL, None)?;
                println!(
                    "{} {name}: volume {} {} dB mute {} hw {} peak {}",
                    ["render", "capture"][n],
                    v.GetMasterVolumeLevelScalar()?,
                    v.GetMasterVolumeLevel()?,
                    v.GetMute()?.as_bool(),
                    v.QueryHardwareSupport()?,
                    m.GetPeakValue()?
                );
                let s = d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)?.GetSessionEnumerator()?;
                for i in 0..s.GetCount()? {
                    let c = s.GetSession(i)?.cast::<IAudioSessionControl2>()?;
                    println!("    pid {} state {}", c.GetProcessId().unwrap_or(0), c.GetState()?.0);
                }
                if name.starts_with("SteelSeries Sonar - Microphone") {
                    mic[n] = Some(d)
                }
            }
        }
        if std::env::args().nth(1).is_none() {
            return Ok(());
        }
        let f = WAVEFORMATEX {
            wFormatTag: 3,
            nChannels: 2,
            nSamplesPerSec: 48000,
            nAvgBytesPerSec: 384000,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let c: IAudioClient = mic[1].take().unwrap().Activate(CLSCTX_ALL, None)?;
        c.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &f, None)?;
        let r: IAudioClient = mic[0].take().unwrap().Activate(CLSCTX_ALL, None)?;
        r.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &f, None)?;
        let (cc, rc): (IAudioCaptureClient, IAudioRenderClient) = (c.GetService()?, r.GetService()?);
        let size = r.GetBufferSize()?;
        let mut seed = 1u32;
        let (mut x, mut y) = (vec![], vec![]);
        c.Start()?;
        let t = Instant::now();
        let mut started = false;
        while t.elapsed() < Duration::from_secs(12) {
            let queued = r.GetCurrentPadding()?;
            let free = (size - queued).min(480);
            if free > 0 && queued < 960 {
                let b = std::slice::from_raw_parts_mut(rc.GetBuffer(free)? as *mut [f32; 2], free as usize);
                for v in b {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    let s = if seed & 1 == 0 { 0.0004f32 } else { -0.0004 };
                    x.push(s);
                    *v = [s; 2];
                }
                rc.ReleaseBuffer(free, 0)?;
                if !started {
                    r.Start()?;
                    started = true;
                }
            }
            while cc.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut fl) = (std::ptr::null_mut(), 0, 0);
                cc.GetBuffer(&mut p, &mut n, &mut fl, None, None)?;
                y.extend(
                    std::slice::from_raw_parts(p as *const [f32; 2], n as usize)
                        .iter()
                        .map(|v| if fl & 2 != 0 { 0.0 } else { v[0] }),
                );
                cc.ReleaseBuffer(n)?;
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        r.Stop()?;
        c.Stop()?;
        // The room is loudest in the bass, so look at the top of the spectrum only.
        let treble = |mut v: Vec<f32>| {
            for _ in 0..8 {
                v = v.windows(2).map(|w| w[1] - w[0]).collect();
            }
            v
        };
        let (x, y) = (treble(x), treble(y));
        // Second by second, because a late write moves everything after it.
        for from in (0..9).map(|s| s * 48000) {
            let part = &x[from..from + 48000];
            let power = part.iter().map(|v| v * v).sum::<f32>();
            let at = |lag: usize| y[from + lag..].iter().zip(part).map(|(a, b)| a * b).sum::<f32>() / power;
            let best = (0..14400)
                .map(|l| (at(l), l))
                .max_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
                .unwrap();
            println!("gain {} after {} frames", best.0, best.1);
        }
        Ok(())
    }
}
