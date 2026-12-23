//! `surround dump <head> <room dB or off> <emphasis> <neutral> <out.f32>`: impulse responses, 8 channels x 2 ears, f32.
//! `surround measure [room dB or off]`: colour, sides and loudness of every head.
//! `surround curve <head> [room dB or off]`: the colour in thirds of an octave.
//! `surround preset <file> <head>`: what comes out of the whole chain with a preset of the app, against what its equaliser
//! asks for. The same sound on both front speakers, first as plain stereo and then with some surround beside it.
//! `surround bench`: time per second of sound, and the slowest buffer.
use rustysteel_dsp::{
    chain::{surround_settings, Chain, Plan},
    eq,
    measure::{colour, decay, delay, frequencies, loudness, range, sides, smooth, spectrum},
    preset::Preset,
    surround::{responses, Filters, Settings, Surround, CHANNELS},
};
use std::{sync::Arc, time::Instant};

fn settings(head: &str, room: Option<&String>) -> Settings {
    Settings {
        head: head.into(),
        room: room.map_or(Some(0.0), |r| r.parse().ok()),
        ..Default::default()
    }
}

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
        "curve" => {
            let c = colour(&responses(&settings(&a[1], a.get(2))).expect("known head"));
            println!("Hz, middle L R, wide L R, centre L R, around");
            for (i, f) in frequencies().enumerate().step_by(4) {
                let two = |x: &[Vec<f64>; 2]| format!("{:6.1} {:6.1}", x[0][i], x[1][i]);
                println!("{f:6.0} {} {} {} {:6.1}", two(&c.middle), two(&c.wide), two(&c.centre), c.around[i]);
            }
        }
        "preset" => {
            let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
            let preset: Preset = serde_json::from_value(file["data"].clone()).unwrap();
            let filters = surround_settings(&preset, &settings(&a[2], None)).and_then(|s| Filters::new(&s));
            let plan = Plan::new(&preset, filters.map(Arc::new), 1.0);
            let play = |beside: f32| {
                let mut chain = Chain::new(&plan, 480);
                let mut x = vec![[0f32; CHANNELS]; 48_000 + 12_000];
                x.iter_mut().for_each(|x| x[4] = beside);
                // Alone, what is beside it, to take it away again
                let mut alone = vec![[0f32; 2]; x.len()];
                Chain::new(&plan, 480).process(&x, &mut alone);
                x[48_000][..2].fill(1.0);
                let mut y = vec![[0f32; 2]; x.len()];
                chain.process(&x, &mut y);
                [0, 1].map(|e| {
                    let h: Vec<f64> = y[48_000..].iter().zip(&alone[48_000..]).map(|(y, a)| (y[e] - a[e]) as f64).collect();
                    let f = spectrum(&h);
                    smooth(|b| f[b].norm_sqr())
                })
            };
            let (stereo, around) = (play(0.0), play(1e-4));
            println!("Hz, equaliser, then how far off left and right are: stereo, with surround");
            for (i, f) in frequencies().enumerate().step_by(4) {
                let want = eq::response(&plan.bands, f, 48_000.0);
                let off = [&stereo[0], &stereo[1], &around[0], &around[1]].map(|x| format!("{:6.1}", x[i] - want));
                println!("{f:6.0} {want:6.1} {}", off.join(" "));
            }
        }
        "measure" => {
            println!("lowest to highest dB over both ears, 100 Hz to 16 kHz, and loudness against plain stereo in dB");
            for head in rustysteel_dsp::head::names() {
                let s = settings(&head, a.get(1));
                let h = responses(&s).expect("known head");
                let raw = responses(&Settings {
                    room: None,
                    emphasis: 0.0,
                    neutral: 0.0,
                    ..s
                })
                .expect("known head");
                let c = colour(&h);
                let both = |x: &[Vec<f64>; 2]| {
                    let all = x.concat();
                    let (l, h) = range(&all);
                    format!("{l:5.1} to {h:4.1} ({:4.1})", loudness(&x[0]).max(loudness(&x[1])))
                };
                let (l, r) = range(&c.around);
                print!("{head:4} middle {} wide {} centre {}", both(&c.middle), both(&c.wide), both(&c.centre));
                println!(" around {l:5.1} to {r:4.1} ({:4.1})", loudness(&c.around));
                print!("     ");
                for c in [0, 1, 4, 6] {
                    let off: Vec<f64> = sides(&h[c]).iter().zip(sides(&raw[c])).map(|(a, b)| (a - b).abs()).collect();
                    let mean = off.iter().sum::<f64>() / off.len() as f64;
                    print!("ch{c} {:4.0} us (raw {:4.0}), ILD off by {mean:3.1} dB; ", delay(&h[c]), delay(&raw[c]));
                }
                println!("decay {:.2} s", decay(&h[0][0], 600));
            }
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
