//! Offline tests only. No endpoint or stream calls.
use super::*;
use std::hint::black_box;

fn flat() -> Chain {
    use rustysteel_dsp::{
        eq::{Band, Kind, SECTIONS},
        polish,
        voice::Settings,
    };
    Chain::new(&Plan {
        settings: Settings::OFF,
        bands: [Band {
            enabled: false,
            q: 1.0,
            frequency: 1000.0,
            gain: 0.0,
            kind: Kind::Peak,
        }; SECTIONS],
        gain: 1.0,
        echo: false,
        changer: None,
        polish: polish::Settings::OFF,
        studio: None,
    })
}

fn sine(i: usize) -> f32 {
    (std::f64::consts::TAU * ((i * 997) % 48000) as f64 / 48000.0).sin() as f32
}

#[test]
fn mapping_and_level() {
    let mut m = vec![];
    first_channel(&mut m, &[-0.8, 0.7, 0.0, 0.9, 1.0, -1.0], 2);
    assert_eq!(m, [[-0.8], [0.0], [1.0]]);
    let mut q = [0u8; 18];
    pcm24(&mut q, &[-1.0, 0.0, 1.0]);
    assert_eq!(q, [1, 0, 128, 1, 0, 128, 0, 0, 0, 0, 0, 0, 255, 255, 127, 255, 255, 127]);
    for a in [0.1, 0.5, 0.7, 0.99, 1.5] {
        let mut dsp = flat();
        let input: Vec<_> = (0..96000).map(|i| [sine(i) * a]).collect();
        let mut v = vec![];
        for chunk in input.chunks(336) {
            dsp.process(chunk, |out| v.extend_from_slice(out.as_flattened()));
        }
        assert_eq!(v.len(), input.len());
        let mut bytes = vec![0; v.len() * 6];
        pcm24(&mut bytes, &v);
        let mut stereo = vec![0.0; v.len() * 2];
        spread(&mut stereo, &v, 2);
        let mut err = 0f32;
        for ((b, s), x) in bytes.as_chunks::<6>().0.iter().zip(stereo.as_chunks::<2>().0).zip(&v) {
            assert_eq!(*s, [*x, *x]);
            assert_eq!(b[..3], b[3..]);
            let unpack = (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8388607.0;
            err = err.max((unpack - x).abs());
        }
        assert!(err <= 1.3e-7);
        let v = &v[48000..];
        let peak = v.iter().map(|x| x.abs()).fold(0f32, f32::max);
        let gain = v.iter().enumerate().map(|(i, x)| *x as f64 * sine(i) as f64).sum::<f64>() / 24000.0;
        let residual = (v
            .iter()
            .enumerate()
            .map(|(i, x)| (*x as f64 - gain * sine(i) as f64).powi(2))
            .sum::<f64>()
            / 24000.0)
            .sqrt()
            / gain;
        println!("level={a} peak={peak} residual/fundamental={residual} max_pcm_error={err}");
        if a <= 0.7 {
            assert_eq!(v, input[48000..].as_flattened());
        }
        assert!(peak <= 0.98);
    }
}

// Simulated 48 kHz clock. All offsets and delays in frames. A packet can arrive
// slightly late. The shared handoff samples again two ms before its final read.
fn simulate(packet: usize, size: usize, shared: bool, ppm: i64, hz: usize, skip: bool, repair: bool) -> (u32, usize, f32) {
    let mut line = Line::default();
    let mut dsp = flat();
    let mut input = vec![[0f32]; packet];
    let mut out = vec![0f32; size];
    let (mut made, mut seed, mut prev, mut step, mut first) = (0usize, 11u32, 0f32, 0f32, 0usize);
    let mut jitter = 0;
    let mut splice = Splice::default();
    for r in 1..=48000 * 15 / size {
        let now = r * size + if shared { 360 } else { 0 };
        let mut lucky = 0;
        loop {
            let due = ((made + packet) as i64 * (1_000_000 + ppm) / 1_000_000) as usize + jitter;
            if due > now {
                break;
            }
            if due > now - if shared { 96 } else { size } {
                lucky += packet;
            }
            // A splice changes the time represented by the samples without changing packet length.
            let offset = if skip && made >= 48000 * 6 { packet } else { 0 };
            for (i, x) in input.iter_mut().enumerate() {
                *x = [0.5 * (std::f64::consts::TAU * (((made + i + offset) * hz) % 48000) as f64 / 48000.0).sin() as f32];
            }
            if repair {
                splice.packet(&mut input, skip && made >= 48000 * 6 && made < 48000 * 6 + packet, false);
            }
            dsp.process(&input, |x| line.put(x.as_flattened()));
            made += packet;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            jitter = (seed >> 16) as usize % 21;
        }
        line.take(&mut out, lucky);
        for (j, &v) in out.iter().enumerate() {
            if first == 0 && v.abs() > 0.001 {
                first = now + j;
            }
            if now > 48000 * 3 {
                step = step.max((v - prev).abs());
            }
            prev = v;
        }
    }
    (line.dry, first, step)
}

#[test]
fn packet_clocks() {
    for packet in [336, 480] {
        for (size, shared) in [(144, false), (240, false), (480, false), (480, true)] {
            for ppm in [-200, 0, 200] {
                let (dry, first, step) = simulate(packet, size, shared, ppm, 997, false, true);
                println!("packet={packet} size={size} shared={shared} drift={ppm} dry={dry} first={first} max_step={step}");
                assert!(first > 0 && first < 2880);
                assert_eq!(dry, 0);
                assert!(step < 0.08);
            }
        }
    }
}

#[test]
fn discontinuity_is_invisible_to_queue() {
    for hz in [225, 425, 997, 1000] {
        let clean = simulate(480, 144, false, 0, hz, false, false);
        let broken = simulate(480, 144, false, 0, hz, true, false);
        let repaired = simulate(480, 144, false, 0, hz, true, true);
        let clean_repair = simulate(480, 144, false, 0, hz, false, true);
        println!("hz={hz} normal {clean:?}, splice {broken:?}, repaired {repaired:?}");
        assert_eq!(clean, clean_repair);
        assert_eq!(broken.0, repaired.0);
        assert_eq!(broken.1, repaired.1);
        if hz % 100 == 25 {
            assert!(repaired.2 < broken.2 * 0.4);
        }
        assert_eq!(broken.0, 0);
        // A gap of 10 ms is a quarter cycle beyond an integer at 225 and 425 Hz.
        // At 1 kHz it removes exactly ten cycles, leaving no waveform change.
        if hz % 100 == 25 {
            assert!(broken.2 > clean.2 * 4.0);
        }
        if hz == 1000 {
            assert_eq!(clean, broken);
        }
    }
}

#[test]
fn stalled_delivery_and_recovery() {
    let mut line = Line::default();
    let mut out = [0.0; 144];
    let mut max_silent = 0;
    let mut silent = 0;
    let mut made = 0;
    let start = Instant::now();
    let mut misses = Misses::new(start);
    let mut fallback = None;
    for r in 1..=4000usize {
        let now = r * 144;
        // Buffer delivery stalls for 36 ms every 3 s, then all pending packets arrive together.
        if r < 1000 || r % 1000 >= 12 {
            while made + 336 <= now {
                line.put(&[0.25; 336]);
                made += 336;
            }
        }
        let dry = line.dry;
        line.take(&mut out, 0);
        if line.dry > dry {
            fallback = misses.missed(start + Duration::from_millis((r * 3) as u64), 0);
        }
        if r >= 1000 && out.iter().all(|v| *v == 0.0) {
            silent += 1;
        } else {
            silent = 0;
        }
        max_silent = max_silent.max(silent);
    }
    println!(
        "delivery stalls dry={} longest full silent blocks={} fallback={fallback:?}",
        line.dry, max_silent
    );
    assert_eq!(line.dry, 3);
    assert_eq!(fallback, Some(1));
    assert!(max_silent > 0);
}

fn cpu_ticks() -> u64 {
    use windows::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentThread, GetThreadTimes},
    };
    let [mut a, mut b, mut k, mut u] = [FILETIME::default(); 4];
    // SAFETY: the thread is the caller and output arguments are distinct.
    unsafe { GetThreadTimes(GetCurrentThread(), &mut a, &mut b, &mut k, &mut u).unwrap() };
    let ticks = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) + f.dwLowDateTime as u64;
    ticks(k) + ticks(u)
}

#[test]
#[ignore = "synthetic instrumentation timing diagnostic, run in release mode"]
fn cost() {
    let source: Vec<_> = (0..336).flat_map(|i| [sine(i) * 0.5; 2]).collect();
    for (size, shared) in [(144, false), (480, true)] {
        for count in [false, true, true, false, false, true] {
            let mut health = Health::default();
            let mut splice = Splice::default();
            let mut dsp = flat();
            let mut line = Line::default();
            let mut mono = Vec::with_capacity(4800);
            let mut out = vec![0f32; size];
            let mut bytes = vec![0u8; size * 6];
            let mut stereo = vec![0f32; size * 2];
            let mut made = 0;
            let begin = Instant::now();
            let base = cpu_ticks();
            for r in 1..=48000 * 120 / size {
                while made + 336 <= r * size {
                    mono.clear();
                    first_channel(&mut mono, black_box(&source), 2);
                    if count {
                        health.packet(black_box(0), &mono, 0);
                        splice.packet(&mut mono, false, false);
                    }
                    dsp.process(&mono, |x| line.put(x.as_flattened()));
                    made += 336;
                }
                line.take(&mut out, 0);
                if shared {
                    spread(&mut stereo, &out, 2);
                    black_box(&stereo);
                } else {
                    fade(&mut out, 1.0, 1.0);
                    pcm24(&mut bytes, &out);
                    black_box(&bytes);
                }
            }
            let cpu = cpu_ticks() - base;
            println!(
                "120s synthetic: size={size} shared={shared} count={count} CPU_100ns={cpu} elapsed_us={} dry={}",
                begin.elapsed().as_micros(),
                line.dry
            );
            assert_eq!(line.dry, 0);
            black_box(health);
        }
    }
}
