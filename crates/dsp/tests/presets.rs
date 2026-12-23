//! Reads a dump of the presets on this machine: a JSON list of `{vad, name, data}`. SteelSeries presets are not in the repository.
//! `RUSTYSTEEL_PRESETS=<file> cargo test -p rustysteel-dsp -- --ignored`
use rustysteel_dsp::{
    eq::{response, Equalizer},
    preset::Preset,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Entry {
    vad: u32,
    name: String,
    data: serde_json::Value,
}

#[test]
#[ignore = "needs a preset dump"]
fn every_preset_loads_and_runs() {
    let text = std::fs::read_to_string(std::env::var("RUSTYSTEEL_PRESETS").unwrap()).unwrap();
    let all: Vec<Entry> = serde_json::from_str(&text).unwrap();
    let (mut listening, mut voice) = (0, 0);
    for e in &all {
        let p: Preset = serde_json::from_value(e.data.clone()).unwrap_or_else(|x| panic!("{} on {}: {x}", e.name, e.vad));
        match p {
            Preset::Listening(_) => listening += 1,
            Preset::Voice(_) => voice += 1,
        }
        let bands = p.equalizer().bands();
        let mut x = vec![[0f32; 1]; 48000];
        x[0] = [1.0];
        Equalizer::<1>::new(&bands, 48000.0).process(&mut x);
        assert!(x.iter().all(|v| v[0].is_finite()), "{}", e.name);
        let sum: f64 = x
            .iter()
            .enumerate()
            .map(|(i, v)| v[0] as f64 * (std::f64::consts::TAU * 1000.0 * i as f64 / 48000.0).cos())
            .sum();
        let im: f64 = x
            .iter()
            .enumerate()
            .map(|(i, v)| v[0] as f64 * (std::f64::consts::TAU * 1000.0 * i as f64 / 48000.0).sin())
            .sum();
        let (got, want) = (20.0 * sum.hypot(im).log10(), response(&bands, 1000.0, 48000.0));
        assert!((got - want).abs() < 0.01, "{}: {got} dB, formula {want} dB", e.name);
    }
    println!("{} presets: {listening} listening, {voice} voice", all.len());
}
