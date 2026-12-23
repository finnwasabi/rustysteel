//! Sound processing without any Windows code, so all of it can be tested by numbers.
pub mod chain;
pub mod eq;
pub mod head;
pub mod level;
pub mod preset;
pub mod speakers;
pub mod surround;

pub fn db(gain: f64) -> f64 {
    10f64.powf(gain / 20.0)
}
