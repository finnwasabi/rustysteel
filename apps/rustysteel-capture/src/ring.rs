//! Encoded packets of the last seconds, one queue per track. Times are in 100 ns units on the performance counter clock.
pub use rustysteel_media::mf::Packet;
use std::collections::VecDeque;

/// More missing than this is no hiccup. A busy graphics card or a capture that starts can take three seconds, and that is no
/// reason to forget the last minute.
const GAP: i64 = 5 * crate::clock::SECOND;

/// Every audio packet is a key packet, so one rule fits both kinds of track.
#[derive(Default)]
pub struct Ring {
    packets: VecDeque<Packet>,
    keep: i64,
}

impl Ring {
    pub fn new(keep: i64) -> Self {
        Self {
            packets: VecDeque::new(),
            keep,
        }
    }

    /// Adds a packet and drops what no clip can need any more, always leaving a key packet in front.
    pub fn push(&mut self, p: Packet) {
        // The PC was asleep. A clip across that would stand still for hours.
        if self.end().is_some_and(|end| p.time - end > GAP) {
            self.packets.clear();
        }
        let oldest = p.end() - self.keep;
        self.packets.push_back(p);
        while let Some(k) = self.packets.iter().skip(1).position(|p| p.key).map(|i| i + 1) {
            if self.packets[k].time > oldest {
                break;
            }
            self.packets.drain(..k);
        }
    }

    pub fn end(&self) -> Option<i64> {
        self.packets.back().map(Packet::end)
    }

    /// From the last key packet at or before `start`, or from the first key packet there is.
    pub fn since(&self, start: i64) -> Vec<Packet> {
        let i = self
            .packets
            .iter()
            .rposition(|p| p.key && p.time <= start)
            .or_else(|| self.packets.iter().position(|p| p.key));
        i.map(|i| self.packets.iter().skip(i).cloned().collect()).unwrap_or_default()
    }

    #[cfg(test)]
    fn times(&self) -> Vec<i64> {
        self.packets.iter().map(|p| p.time).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(time: i64, key: bool) -> Packet {
        Packet {
            data: [0u8; 4].into(),
            time,
            duration: 1,
            key,
        }
    }

    #[test]
    fn keeps_whole_groups_that_cover_the_wanted_time() {
        let mut r = Ring::new(10);
        for t in 0..32 {
            r.push(p(t, t % 5 == 0));
        }
        // end is 32, so time 22 must be there, and 20 is the key packet before it
        assert_eq!(r.times(), (20..32).collect::<Vec<_>>());
    }

    #[test]
    fn a_clip_starts_on_a_key_packet_at_or_before_the_start() {
        let mut r = Ring::new(100);
        for t in 0..20 {
            r.push(p(t, t % 5 == 0));
        }
        assert_eq!(r.since(12)[0].time, 10);
        assert_eq!(r.since(-5)[0].time, 0);
        assert_eq!(r.since(12).len(), 10);
    }

    #[test]
    fn nothing_from_before_a_long_gap_is_kept() {
        let mut r = Ring::new(100 * GAP);
        for t in [0, 1, GAP, 2 * GAP, 3 * GAP + 2, 3 * GAP + 3] {
            r.push(p(t, true));
        }
        assert_eq!(r.times(), [3 * GAP + 2, 3 * GAP + 3]);
    }

    #[test]
    fn a_card_that_was_busy_costs_nothing() {
        let mut r = Ring::new(100 * GAP);
        r.push(p(0, true));
        r.push(p(3 * crate::clock::SECOND, false));
        assert_eq!(r.since(0).len(), 2);
    }

    #[test]
    fn packets_before_the_first_key_are_never_used() {
        let mut r = Ring::new(100);
        for (t, k) in [(0, false), (1, false), (2, true), (3, false)] {
            r.push(p(t, k));
        }
        assert_eq!(r.since(0)[0].time, 2);
        assert!(Ring::new(5).since(0).is_empty());
    }
}
