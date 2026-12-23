//! What a channel costs without any device: time for each 10 ms of sound, for each step on the way.
use rustysteel_audio::mix::Source;
use rustysteel_dsp::{
    chain::{Chain, Plan},
    eq::{Band, Kind},
    level::Limiter,
    surround::{Filters, Settings, CHANNELS},
};
use std::{sync::Arc, time::Instant};

fn middle(what: &str, mut f: impl FnMut()) {
    let mut each: Vec<f64> = (0..6000)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    each.sort_by(f64::total_cmp);
    println!("{what}: {:.1} us", each[each.len() / 2]);
}

fn main() {
    let mut plan = Plan::default();
    for (i, b) in plan.bands[..5].iter_mut().enumerate() {
        *b = Band {
            enabled: true,
            q: 0.7,
            frequency: 60.0 * 3f64.powi(i as i32),
            gain: 3.0,
            kind: Kind::Peak,
        };
    }
    let round = Plan {
        surround: Filters::new(&Settings::default()).map(Arc::new),
        ..plan.clone()
    };
    let sound = |channels: usize| -> Vec<[f32; CHANNELS]> {
        (0..480)
            .map(|i| std::array::from_fn(|c| if c < channels { ((i * (c + 3)) as f32 * 0.01).sin() * 0.2 } else { 0.0 }))
            .collect()
    };
    let mut y = vec![[0f32; 2]; 480];
    for (what, plan) in [("nothing on", &Plan::default()), ("equaliser", &plan), ("equaliser and surround", &round)] {
        for channels in [0, 2, CHANNELS] {
            let (mut c, mut s, x) = (Chain::new(plan, 480), Source::new(plan, true), sound(channels));
            middle(&format!("{what}, {channels} channels, effects alone"), || c.process(&x, &mut y));
            middle(&format!("{what}, {channels} channels, whole way"), || {
                s.push(&x);
                y.fill([0.0; 2]);
                s.mix(&mut y);
            });
        }
    }
    let mut l = Limiter::default();
    for level in [0.2, 0.9, 1.5] {
        let x: Vec<[f32; 2]> = (0..480).map(|i| [(i as f32 * 0.1).sin() * level; 2]).collect();
        middle(&format!("limiter, peaks at {level}"), || {
            y.copy_from_slice(&x);
            l.process(&mut y);
        });
    }
}
