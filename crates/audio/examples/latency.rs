//! Measures the way from a virtual channel to a real device: `latency <channel> <output id> <seconds> <file>`.
//! Plays noise far below hearing (peak 0.0004) into the channel, records what the device plays, and writes both with
//! their start times to files, for `tools/latency.py`. With `running` at the end it measures the program that plays the
//! channels now, RustySteel or Sonar, instead of an engine of its own. The channel `straight` is the real device itself, and
//! `running raw` goes past the effects of Windows.
use rustysteel_audio::{
    device::{self, Choice, Com},
    engine::{Channel, Engine},
};
use rustysteel_dsp::chain::Plan;
use std::{
    fs,
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, Result, GUID, HSTRING},
    Win32::{
        Media::Audio::{
            AudioClientProperties, IAudioCaptureClient, IAudioClient, IAudioClient2, IAudioClock, IAudioRenderClient, IMMDeviceEnumerator,
            MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
            AUDCLNT_STREAMOPTIONS_RAW, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
        },
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    },
};

fn client(id: &str, flags: u32) -> Result<IAudioClient> {
    let mut format = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: 2,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 384_000,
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
        if std::env::args().nth(6).is_some_and(|a| a == "raw") {
            let raw = AudioClientProperties {
                cbSize: size_of::<AudioClientProperties>() as u32,
                Options: AUDCLNT_STREAMOPTIONS_RAW,
                ..Default::default()
            };
            c.cast::<IAudioClient2>()?.SetClientProperties(&raw)?;
        }
        c.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            2_000_000,
            0,
            &format.Format,
            None,
        )?;
        Ok(c)
    }
}

fn save(path: String, x: &[f32]) {
    fs::write(path, x.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
}

fn main() -> Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let _com = Com::new()?;
    let channel = device::list()?
        .into_iter()
        .find(|d| {
            if a[1] == "straight" {
                d.id == a[2]
            } else {
                d.is_virtual() && d.name == a[1]
            }
        })
        .expect("no such channel");
    let running = a.get(5).is_some_and(|m| m == "running") || a[1] == "straight";
    // RustySteel itself keeps the channels awake with silence.
    assert!(running || device::sessions(&channel.id)?.iter().all(|s| !s.1), "something plays there");
    let seconds: u64 = a[3].parse().unwrap();
    let engine = (!running).then(|| {
        Engine::start(
            vec![Channel {
                name: a[1].clone(),
                plan: Plan::default(),
                ..Channel::default()
            }],
            Choice {
                wanted: vec![a[2].clone()],
                ..Choice::default()
            },
            1.0,
        )
    });
    std::thread::sleep(Duration::from_secs(2));
    if let Some(e) = &engine {
        assert_eq!(e.stats().output.as_ref(), Some(&a[2]));
    }
    let (play, record) = (client(&channel.id, 0)?, client(&a[2], AUDCLNT_STREAMFLAGS_LOOPBACK)?);
    let (mut sent, mut heard): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
    let (mut noise, mut first) = (0x9e37_79b9_7f4a_7c15u64, None);
    // SAFETY: every buffer is used only between its Get and Release, with the frames and the format that were asked for.
    unsafe {
        let (out, clock): (IAudioRenderClient, IAudioClock) = (play.GetService()?, play.GetService()?);
        let input: IAudioCaptureClient = record.GetService()?;
        let size = play.GetBufferSize()?;
        record.Start()?;
        play.Start()?;
        let (born, mut clocks) = (Instant::now(), vec![]);
        while born.elapsed() < Duration::from_secs(seconds) {
            let free = size - play.GetCurrentPadding()?;
            if free > 0 {
                let b = std::slice::from_raw_parts_mut(out.GetBuffer(free)? as *mut [f32; 2], free as usize);
                for f in b {
                    noise ^= noise << 13;
                    noise ^= noise >> 7;
                    noise ^= noise << 17;
                    let v = (noise as f64 / u64::MAX as f64 - 0.5) as f32 * 0.0008;
                    sent.push(v);
                    *f = [v; 2];
                }
                out.ReleaseBuffer(free, 0)?;
            }
            let (mut at, mut when) = (0, 0);
            clock.GetPosition(&mut at, Some(&mut when))?;
            if at > 0 {
                clocks.push(when as f64 / 1e7 - at as f64 / clock.GetFrequency()? as f64);
            }
            while input.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut when) = (std::ptr::null_mut(), 0, 0, 0);
                input.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut when))?;
                first.get_or_insert(when as f64 / 1e7);
                heard.extend(std::slice::from_raw_parts(data as *const [f32; 2], frames as usize).iter().map(|f| f[0]));
                input.ReleaseBuffer(frames)?;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        clocks.sort_by(f64::total_cmp);
        println!("{} {}", clocks[clocks.len() / 2], first.unwrap());
    }
    println!("{:?}", engine.map(|e| e.stats()));
    save(format!("{}-sent.f32", a[4]), &sent);
    save(format!("{}-heard.f32", a[4]), &heard);
    Ok(())
}
