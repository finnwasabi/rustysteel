//! The performance counter in 100 ns units. Screen frames and audio packets are stamped with the same clock.
use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub const SECOND: i64 = 10_000_000;

pub fn now() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let mut t = 0;
    // SAFETY: both calls only write the value they are given, and cannot fail on supported Windows versions.
    unsafe {
        let f = *FREQUENCY.get_or_init(|| {
            let mut f = 0;
            let _ = QueryPerformanceFrequency(&mut f);
            f
        });
        let _ = QueryPerformanceCounter(&mut t);
        (t as i128 * SECOND as i128 / f as i128) as i64
    }
}
