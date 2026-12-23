//! Time that the equaliser takes for each second of sound, with ten bands on.
use rustysteel_dsp::eq::{Band, Equalizer, Kind};
use std::time::Instant;

fn main() {
    let bands: Vec<Band> = (0..10)
        .map(|i| Band {
            enabled: true,
            q: 0.7,
            frequency: 31.25 * 2f64.powi(i),
            gain: if i % 2 == 0 { 3.0 } else { -3.0 },
            kind: Kind::Peak,
        })
        .collect();
    let mut eq = Equalizer::<2>::new(&bands, 48_000.0);
    let x: Vec<[f32; 2]> = (0..480).map(|i| [(i as f32 * 0.1).sin() * 0.2, (i as f32 * 0.13).sin() * 0.2]).collect();
    let mut each: Vec<f64> = (0..20_000)
        .map(|_| {
            let mut y = x.clone();
            let t = Instant::now();
            eq.process(&mut y);
            std::hint::black_box(&y);
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    each.sort_by(f64::total_cmp);
    println!("{} us per 10 ms in the middle", each[each.len() / 2]);
}
