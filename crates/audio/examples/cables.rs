//! Our own virtual channels: `cables install`, `cables remove`, `cables list`, and `cables test`, which switches them on, plays
//! into each of them and listens at the other end. All but `list` need an administrator. `cables wire` listens to the microphone
//! only, as it is now, and `cables through` to a program that plays the channels.
use rustysteel_audio::{
    cables,
    device::{self, Com, Device},
    driver::Steam,
    takeover,
};
use std::time::{Duration, Instant};
use windows::{
    core::{Result, HSTRING},
    Win32::{
        Media::Audio::*,
        System::{
            Com::{CoCreateInstance, CLSCTX_ALL},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
    },
};

const CONVERT: u32 = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

fn clock() -> f64 {
    let (mut n, mut f) = (0, 0);
    // SAFETY: both only write the number.
    unsafe {
        let _ = QueryPerformanceCounter(&mut n);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    n as f64 * 1000.0 / f as f64
}

fn client(id: &str) -> Result<IAudioClient> {
    // SAFETY: plain COM calls.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)
    }
}

/// Plays noise on one speaker, and says how long the sound takes to the other end, how loud it is there, and what is on the
/// other speakers.
fn listen(from: &str, to: &str, flags: u32, channels: usize, speaker: usize) -> Result<String> {
    let mut f = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: 0xFFFE,
            nChannels: channels as u16,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 4 * channels as u32,
            nBlockAlign: 4 * channels as u16,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        dwChannelMask: if channels == 8 { 0x63F } else { 3 },
        SubFormat: windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71),
        ..Default::default()
    };
    f.Samples.wValidBitsPerSample = 32;
    let (play, hear) = (client(from)?, client(to)?);
    let (mut sent, mut heard) = (vec![], vec![vec![]; channels]);
    let (mut zero, mut came) = (vec![], vec![]);
    // SAFETY: every buffer is used only between its Get and Release, with the frames and the format that were asked for.
    unsafe {
        play.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT, 400_000, 0, &f.Format, None)?;
        hear.Initialize(AUDCLNT_SHAREMODE_SHARED, CONVERT | flags, 5_000_000, 0, &f.Format, None)?;
        let (out, input): (IAudioRenderClient, IAudioCaptureClient) = (play.GetService()?, hear.GetService()?);
        let size = play.GetBufferSize()?;
        hear.Start()?;
        play.Start()?;
        let (begin, mut s) = (Instant::now(), 0x9e37_79b9_7f4a_7c15u64);
        while begin.elapsed() < Duration::from_secs(3) {
            let left = play.GetCurrentPadding()?;
            if sent.len() > 24_000 {
                zero.push(clock() - (sent.len() as f64 - left as f64) / 48.0);
            }
            let free = size - left;
            if free > 0 {
                let b = std::slice::from_raw_parts_mut(out.GetBuffer(free)? as *mut f32, free as usize * channels);
                b.fill(0.0);
                for frame in b.chunks_mut(channels) {
                    s ^= s << 13;
                    s ^= s >> 7;
                    s ^= s << 17;
                    frame[speaker] = s as i32 as f32 / i32::MAX as f32 * 0.2;
                    sent.push(frame[speaker]);
                }
                out.ReleaseBuffer(free, 0)?;
            }
            while input.GetNextPacketSize()? > 0 {
                let (mut d, mut n, mut f) = (std::ptr::null_mut(), 0, 0);
                input.GetBuffer(&mut d, &mut n, &mut f, None, None)?;
                came.push(clock() - heard[0].len() as f64 / 48.0);
                for frame in std::slice::from_raw_parts(d as *const f32, n as usize * channels).chunks(channels) {
                    heard.iter_mut().zip(frame).for_each(|(h, x)| h.push(*x));
                }
                input.ReleaseBuffer(n)?;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
    let power = |x: &[f32]| 10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).log10();
    let me = &heard[speaker];
    if me.len() < 96_000 {
        return Ok(format!("only {} frames came", me.len()));
    }
    let piece = &me[60_000..84_000];
    let fits = |d: usize| piece.iter().zip(&sent[d..]).step_by(3).map(|(a, b)| (a * b) as f64).sum::<f64>();
    let at = (40_000..80_000).max_by(|a, b| fits(*a).total_cmp(&fits(*b))).unwrap();
    let ms = mean(&came[40..]) + 60_000.0 / 48.0 - mean(&zero) - at as f64 / 48.0;
    let others: Vec<String> = heard.iter().map(|h| format!("{:.1}", power(&h[60_000..84_000]))).collect();
    Ok(format!(
        "{ms:.2} ms, sent {:.2} dB, on the speakers {} dB",
        power(&sent[at..at + 24_000]),
        others.join(" ")
    ))
}

fn show(all: &[(&str, Vec<Device>)]) {
    for (kind, list) in all {
        for d in list {
            println!(
                "{kind}: {} ({}) {} {:?} part {:?}",
                d.name,
                d.adapter,
                d.id,
                device::format(&d.id),
                d.part()
            );
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _com = Com::new().unwrap();
    let lists = || {
        println!("settled: {:?}, own channels: {}", device::settle(), device::own());
        show(&[
            ("out", device::list().unwrap()),
            ("in", device::inputs().unwrap()),
            ("hidden", device::hidden().unwrap()),
        ]);
    };
    match args.first().map(String::as_str) {
        Some("install") => {
            let begin = Instant::now();
            println!("possible: {}", cables::possible());
            println!("installed: {:?} in {:?}", cables::install(), begin.elapsed());
        }
        Some("remove") => println!("removed: {:?}", cables::remove()),
        Some("test") => {
            device::settle().unwrap();
            let names: Vec<String> = ["Game", "Chat", "Media", "Aux", "Microphone"].map(device::channel).into();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let dir = std::env::temp_dir().join("rustysteel-cables");
            println!("shown: {:?}", takeover::show(&dir, &names, names[0], names[1], names[4]));
            std::thread::sleep(Duration::from_secs(1));
            lists();
            println!("default: {:?}", device::default());
            let inputs = device::inputs().unwrap();
            for d in device::list().unwrap().iter().filter(|d| d.part().is_some()) {
                match inputs.iter().find(|i| i.name == d.name) {
                    Some(i) => println!("{}: {:?}", d.name, listen(&d.id, &i.id, 0, 2, 0)),
                    None => {
                        for speaker in [0, 5, 6] {
                            println!("{}: {:?}", d.name, listen(&d.id, &d.id, AUDCLNT_STREAMFLAGS_LOOPBACK, 8, speaker));
                        }
                    }
                }
            }
            println!("hidden: {:?}", takeover::hide(&dir, false));
        }
        // Of the channels that are on now, whoever made them
        Some("wire") => {
            device::settle().unwrap();
            let name = device::channel("Microphone");
            let id = |all: Vec<Device>| all.into_iter().find(|d| d.name == name).unwrap().id;
            let (from, to) = (id(device::list().unwrap()), id(device::inputs().unwrap()));
            println!("{name}: {:?}", listen(&from, &to, 0, 2, 0));
        }
        // With a program that plays the channels, through it: from Game to the real output, and on to the virtual microphone.
        // `through <adapter of an output that can be recorded>`
        Some("through") => {
            device::settle().unwrap();
            let (outputs, inputs) = (device::list().unwrap(), device::inputs().unwrap());
            let game = outputs.iter().find(|d| d.part() == Some("Game")).unwrap();
            let heard = inputs.iter().find(|d| d.part().is_none() && d.adapter.ends_with(&args[1])).unwrap();
            let spoken = inputs.iter().find(|d| d.part() == Some("Microphone")).unwrap();
            for end in [heard, spoken] {
                println!(
                    "{} to {} ({}): {:?}",
                    game.name,
                    end.name,
                    end.adapter,
                    listen(&game.id, &end.id, 0, 2, 0)
                );
            }
        }
        _ => {}
    }
    println!(
        "in the device tree, all and ours: {:?} {:?}",
        Steam::Speakers.installed(),
        Steam::Microphone.installed()
    );
    lists();
}
