//! What the sound path costs: the engine at volume 0, so nothing is heard, first with silence, then with sound in every
//! channel, then what looking at the levels costs, and the waiting microphone. `idle quiet` leaves out the sound, `idle 120` listens to it
//! for two minutes, to count what goes wrong.
//! The sound is noise at -74 dB, because whatever already plays these channels may play it.
use rustysteel_audio::{
    device::{self, Choice, Com, Dial, Gauge},
    engine::{Channel, Engine},
    mic::Mic,
};
use rustysteel_dsp::{
    chain::Plan,
    eq::{Band, Kind},
    surround::{Filters, Settings},
    voice,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::Duration,
};
use windows::{
    core::HSTRING,
    Win32::{
        Media::Audio::{IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED},
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
            Threading::GetCurrentProcess,
            WindowsProgramming::QueryProcessCycleTime,
        },
    },
};

/// Clock cycles, because the usual CPU time misses work shorter than a tick of 15.6 ms.
fn spent() -> f64 {
    let mut cycles = 0;
    // SAFETY: the number lives through the call.
    unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles).expect("own process") };
    cycles as f64
}

/// Cycles in a second of one busy core
fn second() -> f64 {
    let (t, now) = (spent(), std::time::Instant::now());
    while now.elapsed() < Duration::from_millis(500) {}
    (spent() - t) * 2.0
}

fn measure(what: &str, seconds: u64) {
    let one = second();
    std::thread::sleep(Duration::from_secs(2));
    let t = spent();
    std::thread::sleep(Duration::from_secs(seconds));
    println!("{what}: {:.3}% of one core", (spent() - t) / seconds as f64 / one * 100.0);
}

/// Noise in both front speakers of these devices until `stop` is set
fn play(ids: Vec<String>, stop: Arc<AtomicBool>) -> windows::core::Result<()> {
    let _com = Com::new()?;
    // SAFETY: buffers are used only between get and release, in the format of the client.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let mut outs = vec![];
        for id in &ids {
            let c: IAudioClient = all.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)?;
            let f = c.GetMixFormat()?;
            c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, f, None)?;
            let (channels, r) = ((*f).nChannels as usize, c.GetService::<IAudioRenderClient>()?);
            CoTaskMemFree(Some(f.cast()));
            c.Start()?;
            outs.push((c, r, channels));
        }
        let mut seed = 1u32;
        while !stop.load(Relaxed) {
            for (c, r, channels) in &outs {
                let free = c.GetBufferSize()? - c.GetCurrentPadding()?;
                let b = r.GetBuffer(free)?.cast::<f32>();
                for f in std::slice::from_raw_parts_mut(b, free as usize * channels).chunks_exact_mut(*channels) {
                    f.fill(0.0);
                    for x in &mut f[..2] {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *x = (seed as f32 / u32::MAX as f32 - 0.5) * 4e-4;
                    }
                }
                r.ReleaseBuffer(free, 0)?;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    Ok(())
}

fn main() {
    let seconds = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(8);
    let quiet = std::env::args().any(|a| a == "quiet");
    let filters = Filters::new(&Settings::default()).map(Arc::new);
    let mut bands = Plan::default().bands;
    for (i, b) in bands[..5].iter_mut().enumerate() {
        *b = Band {
            enabled: true,
            q: 0.7,
            frequency: 60.0 * 3f64.powi(i as i32),
            gain: 3.0,
            kind: Kind::Peak,
        };
    }
    let channels = ["Gaming", "Chat", "Media"].map(|n| Channel {
        name: format!("SteelSeries Sonar - {n}"),
        plan: Plan {
            surround: filters.clone().filter(|_| n != "Chat"),
            bands,
            ..Plan::default()
        },
        ..Channel::default()
    });
    let engine = Engine::start(channels.to_vec(), Choice::default(), 0.0);
    measure("engine", 8);
    println!("{:?}", engine.stats());
    let com = Com::new().unwrap();
    let ids: Vec<String> = device::list()
        .unwrap()
        .into_iter()
        .filter(|d| channels.iter().any(|c| c.name == d.name))
        .map(|d| d.id)
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    if !quiet {
        let noise = {
            let (i, s) = (ids.clone(), stop.clone());
            std::thread::spawn(move || play(i, s).unwrap())
        };
        measure("engine and the noise it hears", seconds);
        println!("{:?} {:?}", engine.stats(), engine.peaks());
        stop.store(true, Relaxed);
        noise.join().unwrap();
    }
    drop(engine);
    let gauges: Vec<Gauge> = ids.iter().map(|i| Gauge::new(i).unwrap()).collect();
    let cost = |what: &str, f: &dyn Fn()| {
        f();
        let (t, n) = (std::time::Instant::now(), 200);
        (0..n).for_each(|_| f());
        println!("{what}: {:?} each", t.elapsed() / n);
    };
    cost("volume and mute of every channel", &|| gauges.iter().for_each(|g| drop(g.volume())));
    let dials: Vec<Dial> = ids.iter().map(|i| Dial::new(i).unwrap()).collect();
    cost("the same, read only when it changed", &|| dials.iter().for_each(|g| drop(g.volume())));
    cost("finding all devices", &|| drop(device::list()));
    cost("opening the volume of every channel", &|| ids.iter().for_each(|i| drop(Gauge::new(i))));
    drop((gauges, dials, com));
    let plan = voice::Plan {
        settings: voice::Settings::OFF,
        bands: Plan::default().bands,
        gain: 1.0,
        echo: false,
        changer: None,
        polish: rustysteel_dsp::polish::Settings::OFF,
        studio: None,
    };
    let mic = Mic::start(plan, Choice::default(), Choice::default());
    measure("waiting microphone", 8);
    drop(mic);
}
