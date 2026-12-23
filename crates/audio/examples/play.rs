//! Tries the sound path on this machine without the app.
//! `play devices` lists devices. `play run <seconds> <volume> [output id] [another for chat]` runs every channel with
//! surround on.
use rustysteel_audio::{
    device::{self, Choice, Com},
    engine::{Channel, Engine},
};
use rustysteel_dsp::{
    chain::Plan,
    surround::{Filters, Settings},
};
use std::{sync::Arc, time::Duration};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or_default();
    let _com = Com::new().unwrap();
    if arg(1) != "run" {
        for d in device::list().unwrap() {
            println!(
                "{} | {} | {} | volume {:?} | {:?}",
                d.id,
                d.name,
                d.adapter,
                device::volume(&d.id),
                device::format(&d.id)
            );
        }
        println!("hidden: {:?}", device::hidden());
        return;
    }
    let plan = Plan {
        surround: Some(Arc::new(Filters::new(&Settings::default()).unwrap())),
        ..Plan::default()
    };
    let names = ["Gaming", "Media", "Chat"].map(|n| format!("SteelSeries Sonar - {n}"));
    let channels = names.map(|name| Channel {
        output: if name.ends_with("Chat") { arg(5).into() } else { String::new() },
        name,
        plan: plan.clone(),
        own_volume: false,
    });
    let outputs = Choice {
        wanted: a.get(4).cloned().into_iter().collect(),
        ..Choice::default()
    };
    let engine = Engine::start(channels.to_vec(), outputs, arg(3).parse().unwrap());
    for _ in 0..arg(2).parse::<u64>().unwrap() / 5 {
        std::thread::sleep(Duration::from_secs(5));
        println!("{:?} {:?}", engine.stats(), engine.peaks());
    }
}
