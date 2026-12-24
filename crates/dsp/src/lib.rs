//! Sound processing without any Windows code, so all of it can be tested by numbers.
pub mod chain;
pub mod changer;
pub mod clean;
pub mod eq;
pub mod head;
pub mod level;
pub mod loudness;
pub mod measure;
mod net;
pub mod polish;
pub mod preset;
pub mod reduce;
pub mod speakers;
pub mod studio;
pub mod surround;
pub mod voice;

pub fn db(gain: f64) -> f64 {
    10f64.powf(gain / 20.0)
}
