//! Cleans sound from standard input (mono, 48 kHz, 32 bit floats) to standard output, and says how long that took.
//! With the argument `ai` through the network, with two amounts from 0 to 1 through the plain noise reduction.
use rustysteel_dsp::{
    clean::{self, Cleaner},
    reduce::{self, Reducer},
};
use std::io::{Read, Write};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let amounts: Vec<f32> = args.iter().filter_map(|a| a.parse().ok()).collect();
    let mut x = vec![];
    std::io::stdin().read_to_end(&mut x)?;
    let mut x: Vec<[f32; 1]> = x.as_chunks().0.iter().map(|b| [f32::from_le_bytes(*b)]).collect();
    let n = x.len();
    x.resize(n + 960, [0.0]);
    let (mut ai, mut plain) = (Cleaner::<1>::default(), Reducer::<1>::default());
    let mut y = Vec::with_capacity(x.len());
    let mut worst = 0.0f64;
    let start = std::time::Instant::now();
    for b in x.chunks(480) {
        let t = std::time::Instant::now();
        match amounts[..] {
            [steady, knock] => plain.process(b, steady, knock, |b| y.extend_from_slice(b)),
            _ => ai.process(b, 0.0, |b| y.extend_from_slice(b)),
        }
        worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
    }
    let took = start.elapsed().as_secs_f64();
    let seconds = n as f64 / 48_000.0;
    eprintln!(
        "{seconds:.1} s in {took:.3} s, {:.2} % of a core, longest block {worst:.2} ms",
        took / seconds * 100.0
    );
    let late = if amounts.len() == 2 { reduce::LATE } else { clean::LATE };
    let out: Vec<u8> = y[late..late + n].iter().flat_map(|v| v[0].to_le_bytes()).collect();
    std::io::stdout().write_all(&out)
}
