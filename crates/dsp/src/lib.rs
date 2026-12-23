//! Sound processing without any Windows code, so all of it can be tested by numbers.
pub mod eq;
pub mod preset;

pub fn db(gain: f64) -> f64 {
    10f64.powf(gain / 20.0)
}
