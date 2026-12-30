//! Encoded packets of the last seconds, one queue per track. Times are in 100 ns units on the performance counter clock.
//! The bytes lie one after the other in large pieces of memory, because thousands of small ones leave holes between them.
//! A piece goes back to Windows as soon as nothing in it is needed.
use rustysteel_media::mf::Packet;
use std::{collections::VecDeque, sync::Arc};

/// More missing than this is no hiccup. A busy graphics card or a capture that starts can take three seconds, and that is no
/// reason to forget the last minute.
const GAP: i64 = 5 * crate::clock::SECOND;

/// Size of a piece for pictures and for sound. A packet that is larger gets one of its own.
pub const PICTURE: usize = 1 << 20;
pub const SOUND: usize = 1 << 17;

/// Where a packet is, and what is known of it
#[derive(Clone, Copy)]
struct Spot {
    /// Counted from the first piece there ever was
    piece: usize,
    at: usize,
    len: usize,
    time: i64,
    duration: i64,
    key: bool,
}

impl Spot {
    fn new(p: &Packet, piece: usize, at: usize) -> Self {
        Self {
            piece,
            at,
            len: p.data.len(),
            time: p.time,
            duration: p.duration,
            key: p.key,
        }
    }

    fn end(&self) -> i64 {
        self.time + self.duration
    }
}

/// A packet for a clip. Its piece of memory stays as long as this does.
#[derive(Clone)]
pub struct Kept {
    piece: Arc<Vec<u8>>,
    spot: Spot,
}

impl Kept {
    pub fn data(&self) -> &[u8] {
        &self.piece[self.spot.at..][..self.spot.len]
    }

    pub fn time(&self) -> i64 {
        self.spot.time
    }

    pub fn duration(&self) -> i64 {
        self.spot.duration
    }

    pub fn end(&self) -> i64 {
        self.spot.end()
    }

    pub fn key(&self) -> bool {
        self.spot.key
    }

    /// The same bytes at another time
    #[cfg(test)]
    pub fn at(&self, time: i64) -> Self {
        Self {
            piece: self.piece.clone(),
            spot: Spot { time, ..self.spot },
        }
    }
}

impl From<Packet> for Kept {
    fn from(p: Packet) -> Self {
        Self {
            spot: Spot::new(&p, 0, 0),
            piece: Arc::new(p.data.to_vec()),
        }
    }
}

/// Every audio packet is a key packet, so one rule fits both kinds of track.
pub struct Ring {
    packets: VecDeque<Spot>,
    pieces: VecDeque<Arc<Vec<u8>>>,
    /// Pieces that are gone
    gone: usize,
    size: usize,
    keep: i64,
}

impl Ring {
    pub fn new(keep: i64, size: usize) -> Self {
        Self {
            packets: VecDeque::new(),
            pieces: VecDeque::new(),
            gone: 0,
            size,
            keep,
        }
    }

    /// From the next packet on, this much is kept.
    pub fn keep(&mut self, keep: i64) {
        self.keep = keep;
    }

    /// Adds a packet and drops what no clip can need any more, always leaving a key packet in front.
    pub fn push(&mut self, p: &Packet) {
        // The PC was asleep. A clip across that would stand still for hours.
        if self.end().is_some_and(|end| p.time - end > GAP) {
            self.packets.clear();
        }
        let oldest = p.end() - self.keep;
        let spot = self.store(p);
        self.packets.push_back(spot);
        while let Some(k) = self.packets.iter().skip(1).position(|p| p.key).map(|i| i + 1) {
            if self.packets[k].time > oldest {
                break;
            }
            self.packets.drain(..k);
        }
        while self.gone < self.packets[0].piece {
            self.pieces.pop_front();
            self.gone += 1;
        }
    }

    fn store(&mut self, p: &Packet) -> Spot {
        let (len, none) = (p.data.len(), self.pieces.is_empty());
        // A clip that is being written may hold on to the last piece. Nothing is added to that one any more.
        let open = self.pieces.back_mut().and_then(Arc::get_mut).filter(|b| b.capacity() - b.len() >= len);
        let at = match open {
            Some(b) => {
                b.extend_from_slice(&p.data);
                b.len() - len
            }
            None if len == 0 && !none => 0,
            None => {
                let mut b = Vec::with_capacity(self.size.max(len));
                b.extend_from_slice(&p.data);
                self.pieces.push_back(Arc::new(b));
                0
            }
        };
        Spot::new(p, self.gone + self.pieces.len() - 1, at)
    }

    pub fn end(&self) -> Option<i64> {
        self.packets.back().map(Spot::end)
    }

    /// From the last key packet at or before `start`, or from the first key packet there is.
    pub fn since(&self, start: i64) -> Vec<Kept> {
        let i = self
            .packets
            .iter()
            .rposition(|p| p.key && p.time <= start)
            .or_else(|| self.packets.iter().position(|p| p.key));
        let kept = |p: &Spot| Kept {
            piece: self.pieces[p.piece - self.gone].clone(),
            spot: *p,
        };
        i.map(|i| self.packets.iter().skip(i).map(kept).collect()).unwrap_or_default()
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
            data: [time as u8; 4].into(),
            time,
            duration: 1,
            key,
        }
    }

    #[test]
    fn a_continuous_screen_clip_keeps_fifty_seconds_of_game_and_ten_of_desktop() {
        let second = crate::clock::SECOND;
        let mut r = Ring::new(60 * second, 64);
        // Encoded packets are on a single timeline even when pixels change source.
        for t in 0..60 {
            r.push(&Packet {
                data: [if t < 50 { 1 } else { 2 }; 4].into(),
                time: t * second,
                duration: second,
                key: t % 2 == 0,
            });
        }
        let packets = r.since(r.end().unwrap() - 60 * second);
        assert_eq!(packets.len(), 60);
        assert_eq!(packets[0].time(), 0);
        assert_eq!(packets[59].end(), 60 * second);
        assert!(packets[..50].iter().all(|p| p.data() == [1; 4]));
        assert!(packets[50..].iter().all(|p| p.data() == [2; 4]));
    }

    #[test]
    fn keeps_whole_groups_that_cover_the_wanted_time() {
        let mut r = Ring::new(10, 64);
        for t in 0..32 {
            r.push(&p(t, t % 5 == 0));
        }
        // end is 32, so time 22 must be there, and 20 is the key packet before it
        assert_eq!(r.times(), (20..32).collect::<Vec<_>>());
        r.keep(3);
        r.push(&p(32, false));
        assert_eq!(r.times(), (30..33).collect::<Vec<_>>());
    }

    #[test]
    fn a_clip_starts_on_a_key_packet_at_or_before_the_start() {
        let mut r = Ring::new(100, 64);
        for t in 0..20 {
            r.push(&p(t, t % 5 == 0));
        }
        assert_eq!(r.since(12)[0].time(), 10);
        assert_eq!(r.since(-5)[0].time(), 0);
        assert_eq!(r.since(12).len(), 10);
    }

    #[test]
    fn nothing_from_before_a_long_gap_is_kept() {
        let mut r = Ring::new(100 * GAP, 64);
        for t in [0, 1, GAP, 2 * GAP, 3 * GAP + 2, 3 * GAP + 3] {
            r.push(&p(t, true));
        }
        assert_eq!(r.times(), [3 * GAP + 2, 3 * GAP + 3]);
    }

    #[test]
    fn a_card_that_was_busy_costs_nothing() {
        let mut r = Ring::new(100 * GAP, 64);
        r.push(&p(0, true));
        r.push(&p(3 * crate::clock::SECOND, false));
        assert_eq!(r.since(0).len(), 2);
    }

    #[test]
    fn packets_before_the_first_key_are_never_used() {
        let mut r = Ring::new(100, 64);
        for (t, k) in [(0, false), (1, false), (2, true), (3, false)] {
            r.push(&p(t, k));
        }
        assert_eq!(r.since(0)[0].time(), 2);
        assert!(Ring::new(5, 64).since(0).is_empty());
    }

    /// Packets of all sizes, empty ones among them, while clips hold on to some of them
    #[test]
    fn the_bytes_stay_right_and_the_pieces_go() {
        let bytes = |t: i64| match t {
            300..400 => vec![],
            _ => vec![t as u8; [0, 3, 20, 0, 64, 100, 7][t as usize % 7]],
        };
        let mut r = Ring::new(50, 64);
        let mut clips: Vec<Vec<Kept>> = vec![];
        for t in 0..1000 {
            r.push(&Packet {
                data: bytes(t).into(),
                time: t,
                duration: 1,
                key: t % 4 == 0,
            });
            if t % 9 == 0 {
                clips.push(r.since(t - 30));
            }
            if clips.len() > 3 {
                clips.remove(0);
            }
            for k in clips.iter().flatten().chain(&r.since(0)) {
                assert_eq!(k.data(), bytes(k.time()), "{} at {t}", k.time());
            }
            assert_eq!(r.gone, r.packets[0].piece);
        }
        assert!(r.pieces.iter().map(|b| b.capacity()).sum::<usize>() < 54 * 100);
    }
}
