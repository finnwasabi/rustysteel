//! Cleans sound from standard input (mono, 48 kHz, 32 bit floats) to standard output, and says how long that took.
use rustysteel_dsp::clean::{Cleaner, LATE};
use std::io::{Read, Write};

fn main() -> std::io::Result<()> {
    let mut x = vec![];
    std::io::stdin().read_to_end(&mut x)?;
    let mut x: Vec<[f32; 1]> = x.chunks_exact(4).map(|b| [f32::from_le_bytes([b[0], b[1], b[2], b[3]])]).collect();
    let n = x.len();
    x.resize((n + LATE).next_multiple_of(480), [0.0]);
    let mut c = Cleaner::<1>::default();
    let mut y = Vec::with_capacity(x.len());
    let mut worst = 0.0f64;
    let start = std::time::Instant::now();
    for b in x.chunks(480) {
        let t = std::time::Instant::now();
        c.process(b, 0.0, |b| y.extend_from_slice(b));
        worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
    }
    let took = start.elapsed().as_secs_f64();
    let seconds = n as f64 / 48_000.0;
    eprintln!(
        "{seconds:.1} s in {took:.3} s, {:.2} % of a core, longest block {worst:.2} ms",
        took / seconds * 100.0
    );
    let out: Vec<u8> = y[LATE..LATE + n].iter().flat_map(|v| v[0].to_le_bytes()).collect();
    std::io::stdout().write_all(&out)
}
