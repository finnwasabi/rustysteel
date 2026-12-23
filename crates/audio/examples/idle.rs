//! What the sound path costs while nothing plays: the engine at volume 0, so nothing is heard, and the waiting microphone.
use rustysteel_audio::{
    device::Choice,
    engine::{Channel, Engine},
    mic::Mic,
};
use rustysteel_dsp::{
    chain::Plan,
    surround::{Filters, Settings},
    voice,
};
use std::{sync::Arc, time::Duration};
use windows::Win32::System::{Threading::GetCurrentProcess, WindowsProgramming::QueryProcessCycleTime};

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

fn measure(what: &str) {
    let one = second();
    std::thread::sleep(Duration::from_secs(2));
    let t = spent();
    std::thread::sleep(Duration::from_secs(8));
    println!("{what}: {:.3}% of one core", (spent() - t) / 8.0 / one * 100.0);
}

fn main() {
    let filters = Filters::new(&Settings::default()).map(Arc::new);
    let channels = ["Gaming", "Chat", "Media"].map(|n| Channel {
        name: format!("SteelSeries Sonar - {n}"),
        plan: Plan {
            surround: filters.clone().filter(|_| n == "Gaming"),
            ..Plan::default()
        },
        ..Channel::default()
    });
    let engine = Engine::start(channels.to_vec(), Choice::default(), 0.0);
    measure("engine");
    println!("{:?}", engine.stats());
    drop(engine);
    let plan = voice::Plan {
        settings: voice::Settings::OFF,
        bands: Plan::default().bands,
        gain: 1.0,
        echo: false,
    };
    let mic = Mic::start(plan, vec![], Choice::default());
    measure("waiting microphone");
    drop(mic);
}
