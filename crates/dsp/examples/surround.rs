//! `surround dump <head> <room dB or off> <emphasis> <neutral> <out.f32>`: impulse responses, 8 channels x 2 ears, f32.
//! `surround bench`: time per second of sound, and the slowest buffer.
use rustysteel_dsp::surround::{responses, Filters, Settings, Surround, CHANNELS};
use std::{sync::Arc, time::Instant};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a[0].as_str() {
        "dump" => {
            let s = Settings {
                head: a[1].clone(),
                room: a[2].parse().ok(),
                emphasis: a[3].parse().unwrap(),
                neutral: a[4].parse().unwrap(),
                ..Default::default()
            };
            let h = responses(&s).expect("known head");
            let bytes: Vec<u8> = h.iter().flatten().flatten().flat_map(|x| (*x as f32).to_le_bytes()).collect();
            std::fs::write(&a[5], bytes).unwrap();
        }
        "bench" => {
            let t = Instant::now();
            let f = Arc::new(Filters::new(&Settings::default()).unwrap());
            println!("filters ready in {:?}", t.elapsed());
            for channels in [2, CHANNELS] {
                let x: Vec<[f32; CHANNELS]> = (0..480)
                    .map(|i| std::array::from_fn(|c| if c < channels { ((i * (c + 3)) as f32 * 0.01).sin() * 0.2 } else { 0.0 }))
                    .collect();
                let (mut s, mut y) = (Surround::new(f.clone()), vec![[0f32; 2]; 480]);
                let (start, mut each, count) = (Instant::now(), vec![], 5000);
                for _ in 0..count {
                    let t = Instant::now();
                    s.process(&x, &mut y);
                    each.push(t.elapsed().as_secs_f64() * 1e6);
                }
                std::hint::black_box(&y);
                each.sort_by(f64::total_cmp);
                println!(
                    "{channels} channels: {} us per 10 ms buffer on average, {} us in the middle, {} us worst",
                    start.elapsed().as_secs_f64() * 1e6 / count as f64,
                    each[count / 2],
                    each[count - 1]
                );
            }
        }
        _ => panic!("dump or bench"),
    }
}
