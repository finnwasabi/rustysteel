//! Why pictures are recorded twice: nothing moved, the game is slow, or Windows was late with a picture. Goes to the log.
use crate::clock::SECOND;

/// Without a new picture for longer than this, the screen stood still.
const STILL: i64 = SECOND / 10;

/// How many times there were so many milliseconds between two pictures. The last place is for everything longer.
struct Gaps([u32; 101]);

impl Gaps {
    fn add(&mut self, gap: i64) {
        self.0[(gap * 1000 / SECOND).clamp(0, 100) as usize] += 1;
    }

    /// What this share of them is not longer than
    fn at(&self, percent: u64) -> usize {
        let all: u64 = self.0.iter().map(|n| *n as u64).sum();
        let mut sum = 0;
        self.0
            .iter()
            .position(|n| {
                sum += *n as u64;
                sum * 100 >= all * percent
            })
            .unwrap_or(0)
    }
}

pub struct Rhythm {
    frame: i64,
    /// Frames since the last new picture
    run: i64,
    frames: i64,
    /// Repeated while pictures were coming
    missed: i64,
    /// Repeated while the screen stood still
    still: i64,
    usual: Gaps,
    late: Gaps,
}

impl Rhythm {
    pub fn new(fps: u32) -> Self {
        Self {
            frame: SECOND / fps as i64,
            run: 0,
            frames: 0,
            missed: 0,
            still: 0,
            usual: Gaps([0; 101]),
            late: Gaps([0; 101]),
        }
    }

    /// One frame of the recording. A new picture comes with the time since the one that Windows had before it.
    pub fn step(&mut self, new: Option<i64>) {
        self.frames += 1;
        let Some(gap) = new else {
            self.run += 1;
            return;
        };
        let run = std::mem::take(&mut self.run);
        if run * self.frame >= STILL {
            self.still += run;
            return;
        }
        self.usual.add(gap);
        if run > 0 {
            self.missed += run;
            self.late.add(gap);
        }
    }

    /// What happened since the last time, when anything was repeated
    pub fn tell(&mut self) -> Option<String> {
        let new = Self::new((SECOND / self.frame) as u32);
        let Self {
            frames,
            missed,
            still,
            usual,
            late,
            ..
        } = std::mem::replace(self, new);
        (missed + still > 0).then(|| {
            format!(
                "of {frames} frames {still} stood still and {missed} had no new picture in time; pictures came every {} ms \
                 (95 % within {}), before a repeat after {} ms (95 % within {})",
                usual.at(50),
                usual.at(95),
                late.at(50),
                late.at(95)
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stillness_is_not_lateness() {
        let mut r = Rhythm::new(60);
        let ms = |n: i64| Some(n * SECOND / 1000);
        (0..100).for_each(|_| r.step(ms(8)));
        assert!(r.tell().is_none());
        (0..98).for_each(|_| r.step(ms(8)));
        r.step(None);
        r.step(ms(24));
        (0..30).for_each(|_| r.step(None));
        r.step(ms(510));
        let told = r.tell().unwrap();
        assert!(told.starts_with("of 131 frames 30 stood still and 1 had"), "{told}");
        assert!(told.contains("every 8 ms (95 % within 8), before a repeat after 24 ms"), "{told}");
        assert!(r.tell().is_none());
    }
}
