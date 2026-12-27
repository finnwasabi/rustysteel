//! The performance counter in 100 ns units. Screen frames and audio packets are stamped with the same clock.
use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub const SECOND: i64 = 10_000_000;

pub fn now() -> i64 {
    let mut t = 0;
    // SAFETY: only writes the value it is given.
    let _ = unsafe { QueryPerformanceCounter(&mut t) };
    of(t)
}

/// The time of a value of the counter
pub fn of(count: i64) -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let f = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        // SAFETY: only writes the value it is given, and cannot fail on supported Windows versions.
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f
    });
    (count as i128 * SECOND as i128 / f as i128) as i64
}
