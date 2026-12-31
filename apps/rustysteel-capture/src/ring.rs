//! Encoded packets of the last seconds, one queue per track. Times are in 100 ns units on the performance counter clock.
//! The bytes lie one after the other in large pieces of memory, because thousands of small ones leave holes between them.
//! A piece goes back to Windows as soon as nothing in it is needed.
use rustysteel_media::mf::Packet;
use std::{collections::VecDeque, fmt, sync::Arc};

/// More missing than this is no hiccup. A busy graphics card or a capture that starts can take three seconds, and that is no
/// reason to forget the last minute.
const GAP: i64 = 5 * crate::clock::SECOND;

/// Size of a piece for pictures and for sound. A packet that is larger gets one of its own.
pub const PICTURE: usize = 1 << 20;
pub const SOUND: usize = 1 << 17;

/// Nominal seconds of pictures without a key packet that are put up with. One is asked for every second, but a driver may take
/// its time.
const KEYLESS: u64 = 10;

/// Bytes a second on top of the bitrate. Key pictures of a large screen do not get smaller than the codec can make them.
const FLOOR: u64 = 256 << 10;

/// Why a picture was not taken
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureError {
    /// A time or duration that cannot be
    Malformed,
    /// No key packet for far too long
    NoKey,
    /// Far more packets or bytes than the settings can explain
    OverBudget,
}

impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the encoder gave a picture with an impossible time",
            Self::NoKey => "the encoder gave no key picture for too long",
            Self::OverBudget => "the encoder gave far more than its bitrate and frame rate allow",
        })
    }
}

impl std::error::Error for PictureError {}

/// What the pictures may take, from the settings of the encoder. Twice the nominal rate, so that no ordinary peak is refused.
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    bytes: u64,
    fps: u64,
    hard_bytes: u64,
}

impl Budget {
    pub fn new(kbps: u32, fps: u32) -> Self {
        Self {
            bytes: 2 * 125 * kbps as u64 + FLOOR,
            fps: fps.max(1) as u64,
            hard_bytes: rustysteel_common::config::memory_for_clips(),
        }
    }

    /// Counted in packets and not in time, as key packets are: a busy PC records fewer pictures a second.
    fn keyless(&self) -> u64 {
        KEYLESS * self.fps
    }

    /// Most packets and bytes in a ring that keeps this much, with room for the long group in front
    fn most(&self, keep: i64) -> (usize, usize) {
        let seconds = (keep.max(0) as u64).div_ceil(crate::clock::SECOND as u64) + KEYLESS;
        let size = |rate: u64| usize::try_from(rate.saturating_mul(seconds)).unwrap_or(usize::MAX);
        (
            size(2 * self.fps),
            size(self.bytes).min(usize::try_from(self.hard_bytes).unwrap_or(usize::MAX)),
        )
    }

    /// Most packets and bytes on their way to the ring at once
    pub fn batch(&self) -> (usize, usize) {
        self.most(0)
    }
}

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

/// Why a cursor cannot go on
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    /// Packets were dropped before they were read
    Overrun,
    /// Time went backward or jumped too far ahead
    Discontinuity,
    /// A single packet is larger than the byte limit
    PacketTooLarge,
    /// The cursor is ahead of everything this ring ever held
    InvalidCursor,
    /// A limit of zero
    InvalidLimit,
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Overrun => "packets were dropped before they were read",
            Self::Discontinuity => "the packet times are not continuous",
            Self::PacketTooLarge => "a packet is larger than the byte limit",
            Self::InvalidCursor => "the cursor does not belong to this ring",
            Self::InvalidLimit => "the packet and byte limits must not be zero",
        })
    }
}

impl std::error::Error for ReadError {}

/// A place in a ring for a reader that takes every packet once. The ring knows nothing of it and drops packets as always.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// Sequence number of the next packet to look at
    next: u64,
    start: i64,
    /// A key packet must come first and has not come yet
    key: bool,
    last_time: Option<i64>,
    last_end: Option<i64>,
}

impl Cursor {
    /// Whether the packet comes before the first one that is wanted
    fn skips(&self, p: &Spot) -> bool {
        (self.last_time.is_none() && p.time < self.start) || (self.key && !p.key)
    }

    /// Whether the packet does not follow on the last one that was read
    fn breaks(&self, p: &Spot) -> bool {
        self.last_time.is_some_and(|time| p.time < time) || self.last_end.is_some_and(|end| p.time.saturating_sub(end) > GAP)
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
    /// Sequence number of the packet in front, which is also how many are gone
    first_sequence: u64,
    /// Sequence number the next packet gets
    next_sequence: u64,
    /// Sum of the lengths of `packets`
    bytes: usize,
    /// Packets since the last key packet, those that are gone among them
    keyless: u64,
    keyless_since: Option<i64>,
    /// Actual allocated capacities of pieces still owned by this ring.
    allocated: usize,
}

impl Ring {
    pub fn new(keep: i64, size: usize) -> Self {
        Self {
            packets: VecDeque::new(),
            pieces: VecDeque::new(),
            gone: 0,
            size,
            keep,
            first_sequence: 0,
            next_sequence: 0,
            bytes: 0,
            keyless: 0,
            keyless_since: None,
            allocated: 0,
        }
    }

    /// From the next packet on, this much is kept.
    pub fn keep(&mut self, keep: i64) {
        self.keep = keep;
    }

    /// Adds a packet and drops what no clip can need any more, always leaving a key packet in front.
    pub fn push(&mut self, p: &Packet) {
        // The PC was asleep. A clip across that would stand still for hours.
        if self.gap(p) {
            self.packets.clear();
            self.bytes = 0;
            self.first_sequence = self.next_sequence;
            self.keyless_since = None;
        }
        let oldest = p.end() - self.keep;
        let spot = self.store(p);
        self.packets.push_back(spot);
        self.bytes += spot.len;
        self.keyless = if spot.key { 0 } else { self.keyless.saturating_add(1) };
        if spot.key || self.keyless_since.is_none() {
            self.keyless_since = Some(spot.time);
        }
        self.next_sequence += 1;
        self.trim(oldest);
    }

    /// Like `push`, for pictures from a driver that may do anything. A packet that is refused is not added, and what can be
    /// decoded stays: at most, groups that are older than the ring has to keep are gone.
    pub fn push_picture(&mut self, p: &Packet, budget: &Budget) -> Result<(), PictureError> {
        if p.time < 0 || (p.key && p.data.is_empty()) || !(0..=GAP).contains(&p.duration) || p.time.checked_add(p.duration).is_none() {
            return Err(PictureError::Malformed);
        }
        let gap = self.gap(p);
        // Time that the PC was asleep is not held against the encoder. The count goes on, so gaps do not hide a storm.
        let too_old = !gap
            && self
                .keyless_since
                .is_some_and(|start| p.time.saturating_sub(start) > KEYLESS as i64 * crate::clock::SECOND);
        if !p.key && (self.keyless >= budget.keyless() || too_old) {
            return Err(PictureError::NoKey);
        }
        // Asked for each time, because `keep` changes with the rules for automatic clips.
        let (most, most_bytes) = budget.most(self.keep);
        let len = p.data.len();
        if gap {
            // Nothing of the old will be left, so only the packet itself counts.
            if self.size.max(len) > most_bytes {
                return Err(PictureError::OverBudget);
            }
            self.packets.clear();
            self.first_sequence = self.next_sequence;
            self.bytes = 0;
            self.gone += self.pieces.len();
            self.pieces.clear();
            self.allocated = 0;
            // `push` finds no gap any more, so the new timeline starts here.
            self.keyless_since = None;
        } else {
            let over = |r: &Self| {
                r.packets.len() >= most || r.bytes.saturating_add(len) > most_bytes || r.allocated.saturating_add(r.new_piece(len)) > most_bytes
            };
            if over(self) {
                // `keep` may just have become shorter.
                self.trim(p.time + p.duration - self.keep);
                if over(self) {
                    return Err(PictureError::OverBudget);
                }
            }
        }
        self.push(p);
        Ok(())
    }

    /// Whether too much is missing before this packet
    fn gap(&self, p: &Packet) -> bool {
        self.end().is_some_and(|end| p.time - end > GAP)
    }

    /// Drops the groups in front that are not needed for anything from `oldest` on, and their pieces.
    fn trim(&mut self, oldest: i64) {
        while let Some(k) = self.packets.iter().skip(1).position(|p| p.key).map(|i| i + 1) {
            if self.packets[k].time > oldest {
                break;
            }
            self.bytes -= self.packets.drain(..k).map(|p| p.len).sum::<usize>();
            self.first_sequence += k as u64;
        }
        let Some(first) = self.packets.front().map(|p| p.piece) else { return };
        while self.gone < first {
            if let Some(piece) = self.pieces.pop_front() {
                self.allocated -= piece.capacity();
            }
            self.gone += 1;
        }
    }

    /// The extra allocation needed to keep this packet. Shared pieces cannot be
    /// appended to, even if they have unused capacity.
    fn new_piece(&self, len: usize) -> usize {
        match self.pieces.back() {
            Some(piece) if len == 0 || (Arc::strong_count(piece) == 1 && Arc::weak_count(piece) == 0 && piece.capacity() - piece.len() >= len) => 0,
            _ => self.size.max(len),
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
                self.allocated += b.capacity();
                self.pieces.push_back(Arc::new(b));
                0
            }
        };
        Spot::new(p, self.gone + self.pieces.len() - 1, at)
    }

    pub fn end(&self) -> Option<i64> {
        self.packets.back().map(Spot::end)
    }

    fn kept(&self, p: &Spot) -> Kept {
        Kept {
            piece: self.pieces[p.piece - self.gone].clone(),
            spot: *p,
        }
    }

    /// From the last key packet at or before `start`, or from the first key packet there is.
    pub fn since(&self, start: i64) -> Vec<Kept> {
        let i = self
            .packets
            .iter()
            .rposition(|p| p.key && p.time <= start)
            .or_else(|| self.packets.iter().position(|p| p.key));
        i.map(|i| self.packets.iter().skip(i).map(|p| self.kept(p)).collect()).unwrap_or_default()
    }

    /// A cursor at the first packet at or after `start`, which may be still to come. With `key` that is the first key packet
    /// there, never the one before. Fails if packets from `start` on may be gone already.
    pub fn cursor(&self, start: i64, key: bool) -> Result<Cursor, ReadError> {
        if self.first_sequence > 0 && self.packets.front().is_some_and(|p| p.time > start) {
            return Err(ReadError::Overrun);
        }
        let next = self
            .packets
            .iter()
            .position(|p| p.time >= start && (p.key || !key))
            .map_or(self.next_sequence, |i| self.first_sequence + i as u64);
        Ok(Cursor {
            next,
            start,
            key,
            last_time: None,
            last_end: None,
        })
    }

    /// The packets the cursor has not seen yet. Looks at no more than `max_packets`, skipped ones among them, and returns no
    /// more than `max_bytes`, so an empty result can also mean that all of them were skipped.
    /// Good packets in front of a bad one are returned first, and the next call reports the error. An error leaves the cursor
    /// where it was.
    /// Nothing is copied, so whoever holds on to the newest packet keeps the last piece closed. A reader that does so all the
    /// time needs `after_owned`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn after(&self, cursor: &mut Cursor, max_packets: usize, max_bytes: usize) -> Result<Vec<Kept>, ReadError> {
        let spots = self.unread(cursor, max_packets, max_bytes)?;
        Ok(spots.iter().map(|p| self.kept(p)).collect())
    }

    /// Like `after`, but the packets are copied into one piece of their own. The ring's pieces are never shared, so the reader
    /// can hold on to a packet while the ring goes on filling its last piece.
    pub fn after_owned(&self, cursor: &mut Cursor, max_packets: usize, max_bytes: usize) -> Result<Vec<Kept>, ReadError> {
        let mut spots = self.unread(cursor, max_packets, max_bytes)?;
        if spots.is_empty() {
            return Ok(Vec::new());
        }
        let mut batch = Vec::with_capacity(spots.iter().map(|p| p.len).sum());
        for p in &mut spots {
            let at = batch.len();
            batch.extend_from_slice(&self.pieces[p.piece - self.gone][p.at..][..p.len]);
            (p.piece, p.at) = (0, at);
        }
        let piece = Arc::new(batch);
        Ok(spots.into_iter().map(|spot| Kept { piece: piece.clone(), spot }).collect())
    }

    /// The bounded read behind `after` and `after_owned`
    fn unread(&self, cursor: &mut Cursor, max_packets: usize, max_bytes: usize) -> Result<Vec<Spot>, ReadError> {
        if max_packets == 0 || max_bytes == 0 {
            return Err(ReadError::InvalidLimit);
        }
        if cursor.next > self.next_sequence {
            return Err(ReadError::InvalidCursor);
        }
        if cursor.next < self.first_sequence {
            return Err(ReadError::Overrun);
        }
        let from = (cursor.next - self.first_sequence) as usize;
        let (mut now, mut room, mut packets) = (*cursor, max_bytes, Vec::new());
        for p in self.packets.range(from..).take(max_packets) {
            if now.skips(p) {
                now.next += 1;
                continue;
            }
            let error = if now.breaks(p) {
                Some(ReadError::Discontinuity)
            } else if p.len > max_bytes {
                Some(ReadError::PacketTooLarge)
            } else {
                None
            };
            match error {
                Some(e) if packets.is_empty() => return Err(e),
                Some(_) => break,
                None if p.len > room => break,
                None => {}
            }
            room -= p.len;
            packets.push(*p);
            now.next += 1;
            now.key = false;
            now.last_time = Some(p.time);
            now.last_end = Some(p.end());
        }
        *cursor = now;
        Ok(packets)
    }

    #[cfg(test)]
    fn times(&self) -> Vec<i64> {
        self.packets.iter().map(|p| p.time).collect()
    }

    /// Actual bytes of all pieces
    #[cfg(test)]
    pub fn allocated(&self) -> usize {
        self.allocated
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Length of picture `n` at this bitrate, with a key picture every second that is eight times the mean
    pub fn realistic(kbps: usize, fps: usize, n: usize) -> usize {
        let mean = kbps * 125 / fps;
        if n.is_multiple_of(fps) {
            8 * mean
        } else {
            mean * (fps - 8) / (fps - 1)
        }
    }

    fn p(time: i64, key: bool) -> Packet {
        Packet {
            data: [time as u8; 4].into(),
            time,
            duration: 1,
            key,
        }
    }

    fn sized(time: i64, len: usize) -> Packet {
        Packet {
            data: vec![time as u8; len].into(),
            time,
            duration: 1,
            key: true,
        }
    }

    fn times(packets: &[Kept]) -> Vec<i64> {
        packets.iter().map(Kept::time).collect()
    }

    const SECOND: i64 = crate::clock::SECOND;

    fn picture(time: i64, duration: i64, len: usize, key: bool) -> Packet {
        Packet {
            data: vec![7; len].into(),
            time,
            duration,
            key,
        }
    }

    #[test]
    fn ordinary_pictures_are_kept_as_by_push() {
        let (fps, kbps) = (30, 4_000);
        let budget = Budget::new(kbps, fps as u32);
        let frame = SECOND / fps;
        let mut checked = Ring::new(10 * SECOND, PICTURE);
        let mut plain = Ring::new(10 * SECOND, PICTURE);
        let mut c = checked.cursor(0, true).unwrap();
        for i in 0..40 * fps {
            if i == 20 * fps {
                checked.keep(5 * SECOND);
                plain.keep(5 * SECOND);
            }
            let key = i % fps == 0;
            // As much as the bitrate says, and a large key picture on top
            let len = kbps as usize * 125 / fps as usize * if key { 8 } else { 1 };
            let p = picture(i * frame, frame, len, key);
            assert_eq!(checked.push_picture(&p, &budget), Ok(()));
            plain.push(&p);
            assert_eq!(times(&checked.after(&mut c, 10, PICTURE).unwrap()), [i * frame]);
            assert_eq!(checked.times(), plain.times());
            assert_eq!(checked.first_sequence, plain.first_sequence);
            assert_eq!(checked.bytes, checked.packets.iter().map(|p| p.len).sum::<usize>());
        }
    }

    #[test]
    fn a_storm_without_key_pictures_ends_and_leaves_the_clip() {
        let budget = Budget::new(1_000, 15);
        let frame = SECOND / 15;
        for first in [true, false] {
            let mut r = Ring::new(5 * SECOND, 64);
            let mut taken = 0;
            let error = loop {
                match r.push_picture(&picture(taken * frame, frame, 4, first && taken == 0), &budget) {
                    Ok(()) => taken += 1,
                    Err(e) => break e,
                }
                assert!(taken < 1000);
            };
            assert_eq!(error, PictureError::NoKey);
            assert_eq!(taken, 150 + first as i64);
            assert_eq!(r.since(0).len(), if first { 151 } else { 0 });
        }
    }

    /// The manual recording always holds the newest picture, because its length is only known when the next one is there.
    #[test]
    fn a_reader_that_holds_the_newest_picture_does_not_use_up_the_budget() {
        let (kbps, fps, seconds) = (20_000, 60, 13);
        let budget = Budget::new(kbps, fps as u32);
        let keep = 5 * SECOND;
        let cap = budget.most(keep).1;
        let at = |n: i64| n * SECOND / fps;
        let record = |owned: bool| -> Result<usize, (i64, PictureError)> {
            let mut r = Ring::new(keep, PICTURE);
            let mut c = r.cursor(0, true).unwrap();
            let mut held: Option<Kept> = None;
            let mut peak = 0;
            for n in 0..seconds * fps {
                let len = realistic(kbps as usize, fps as usize, n as usize);
                let p = Packet {
                    data: vec![n as u8; len].into(),
                    time: at(n),
                    duration: at(n + 1) - at(n),
                    key: n % fps == 0,
                };
                r.push_picture(&p, &budget).map_err(|e| (n, e))?;
                if let Some(before) = &held {
                    assert_eq!(before.time(), at(n - 1));
                    assert_eq!(before.data().first(), Some(&((n - 1) as u8)));
                    assert_eq!(before.data().last(), Some(&((n - 1) as u8)));
                }
                assert_eq!(r.allocated, r.pieces.iter().map(|b| b.capacity()).sum::<usize>());
                peak = peak.max(r.allocated);
                let read = if owned {
                    r.after_owned(&mut c, 64, 8 << 20)
                } else {
                    r.after(&mut c, 64, 8 << 20)
                };
                let mut packets = read.unwrap();
                assert_eq!(times(&packets), [at(n)]);
                held = packets.pop();
            }
            assert!(r.first_sequence > 0, "the ring has rolled");
            Ok(peak)
        };
        let peak = record(true).unwrap();
        println!("{seconds} s through a ring of 5 s: {peak} of {cap} bytes allocated");
        assert!(peak <= cap);
        // Six seconds of payload are 15 MB. The rest is what is left over at the end of the pieces.
        assert!(peak < 32 << 20, "{peak}");
        // Without the copy each picture takes a whole piece, which is what the budget is there to stop.
        assert_eq!(record(false).unwrap_err().1, PictureError::OverBudget);
    }

    #[test]
    fn a_reader_that_holds_its_sound_leaves_the_last_piece_open() {
        let mut r = Ring::new(5 * SECOND, SOUND);
        let mut c = r.cursor(0, true).unwrap();
        let mut held = vec![];
        for n in 0..600 {
            r.push(&sized(n * SECOND / 47, 2000));
            // Every other time the batch before is still being held.
            if n % 2 == 0 {
                held = r.after_owned(&mut c, 64, 8 << 20).unwrap();
            }
            assert!(!held.is_empty());
            assert!(r.allocated <= 6 * SOUND, "{}", r.allocated);
        }
    }

    #[test]
    fn owned_reads_follow_the_same_rules_and_share_one_batch() {
        let mut r = Ring::new(100, 16);
        // The last one goes back in time.
        for (t, len) in [(0, 4), (1, 4), (2, 6), (3, 0), (4, 10), (2, 3)] {
            r.push(&sized(t, len));
        }
        let start = r.cursor(0, true).unwrap();
        let all = |packets: &[Kept]| {
            let each = packets.iter().map(|k| (k.time(), k.duration(), k.key(), k.data().to_vec()));
            each.collect::<Vec<_>>()
        };
        for (packets, bytes) in [(100, 1000), (2, 1000), (100, 10), (100, 9), (0, 10), (10, 0)] {
            let (mut a, mut b) = (start, start);
            let error = loop {
                let shared = r.after(&mut a, packets, bytes);
                let owned = r.after_owned(&mut b, packets, bytes);
                assert_eq!(a, b);
                match (shared, owned) {
                    (Ok(shared), Ok(owned)) => {
                        assert!(!owned.is_empty());
                        assert_eq!(all(&shared), all(&owned));
                        drop(shared);
                        assert!(r.pieces.iter().all(|p| Arc::strong_count(p) == 1));
                        assert!(owned.iter().all(|k| Arc::ptr_eq(&k.piece, &owned[0].piece)));
                        assert_eq!(owned[0].piece.len(), owned.iter().map(|k| k.data().len()).sum::<usize>());
                    }
                    (Err(shared), Err(owned)) => {
                        assert_eq!(shared, owned);
                        break owned;
                    }
                    _ => panic!("only one of the reads failed"),
                }
            };
            let expected = match (packets, bytes) {
                (0, _) | (_, 0) => ReadError::InvalidLimit,
                (_, 9) => ReadError::PacketTooLarge,
                _ => ReadError::Discontinuity,
            };
            assert_eq!(error, expected);
        }
        r.keep(3);
        r.push(&sized(20, 4));
        let mut c = start;
        assert_eq!(r.after_owned(&mut c, 100, 1000).err(), Some(ReadError::Overrun));
        assert_eq!(c, start);
    }

    #[test]
    fn sleep_does_not_count_as_time_without_a_key_picture() {
        let budget = Budget::new(1_000, 15);
        let mut r = Ring::new(5 * SECOND, 64);
        assert_eq!(r.push_picture(&picture(0, 1, 4, true), &budget), Ok(()));
        let woke = 100 * GAP;
        for t in [0, 4, 8, 10] {
            assert_eq!(r.push_picture(&picture(woke + t * SECOND, 1, 4, false), &budget), Ok(()));
        }
        // From there on the time counts as always.
        let late = woke + 10 * SECOND + 1;
        assert_eq!(r.push_picture(&picture(late, 1, 4, false), &budget), Err(PictureError::NoKey));
        assert_eq!(r.push_picture(&picture(late, 1, 4, true), &budget), Ok(()));
        assert_eq!(times(&r.since(0)), [late]);
    }

    #[test]
    fn long_gaps_do_not_hide_missing_key_pictures() {
        let budget = Budget::new(1_000, 15);
        let mut r = Ring::new(5 * SECOND, 64);
        let most = budget.keyless() as i64;
        for n in 0..most {
            assert_eq!(r.push_picture(&picture(n * 3 * GAP, 1, 4, false), &budget), Ok(()));
        }
        let next = most * 3 * GAP;
        assert_eq!(r.push_picture(&picture(next, 1, 4, false), &budget), Err(PictureError::NoKey));
        // A real keyframe after a sleep gap establishes a valid new timeline.
        assert_eq!(r.push_picture(&picture(next, 1, 4, true), &budget), Ok(()));
        assert_eq!(r.since(0).len(), 1);
    }

    #[test]
    fn actual_piece_capacity_is_bounded_even_when_a_reader_pins_each_piece() {
        let budget = Budget {
            bytes: 100,
            fps: 15,
            hard_bytes: 200,
        };
        let mut ring = Ring::new(5 * SECOND, 64);
        let mut snapshots = Vec::new();
        for t in 0..3 {
            ring.push_picture(&picture(t, 1, 4, true), &budget).unwrap();
            snapshots.push(ring.since(t));
        }
        assert_eq!(ring.allocated, 192);
        assert_eq!(ring.push_picture(&picture(3, 1, 4, true), &budget), Err(PictureError::OverBudget));
        assert_eq!(ring.since(0).len(), 3);
    }

    #[test]
    fn too_many_bytes_are_refused_and_the_rest_can_be_read() {
        let budget = Budget::new(1, 15);
        let mut r = Ring::new(5 * SECOND, 64);
        let mut c = r.cursor(0, true).unwrap();
        let most = budget.most(5 * SECOND).1;
        for t in 0..4 {
            assert_eq!(r.push_picture(&picture(t, 1, most / 4, true), &budget), Ok(()));
        }
        let next = picture(4, 1, most / 4, true);
        assert_eq!(r.push_picture(&next, &budget), Err(PictureError::OverBudget));
        // Not even after a gap, and that costs nothing either.
        let huge = picture(3 * GAP, 1, most + 1, true);
        assert_eq!(r.push_picture(&huge, &budget), Err(PictureError::OverBudget));
        assert_eq!(times(&r.since(0)), [0, 1, 2, 3]);
        assert_eq!(times(&r.after(&mut c, 10, most).unwrap()), [0, 1, 2, 3]);
        // A rule that needs more makes room.
        r.keep(20 * SECOND);
        assert_eq!(r.push_picture(&next, &budget), Ok(()));
        assert_eq!(times(&r.after(&mut c, 10, most).unwrap()), [4]);
    }

    #[test]
    fn too_many_packets_are_refused() {
        let budget = Budget::new(1_000, 15);
        let mut r = Ring::new(5 * SECOND, 64);
        let most = budget.most(5 * SECOND).0;
        for _ in 0..most {
            assert_eq!(r.push_picture(&picture(0, 0, 1, true), &budget), Ok(()));
        }
        assert_eq!(r.push_picture(&picture(0, 0, 1, true), &budget), Err(PictureError::OverBudget));
        assert_eq!(r.packets.len(), most);
    }

    #[test]
    fn a_shorter_ring_drops_the_old_before_it_refuses() {
        let budget = Budget::new(1, 15);
        let len = budget.bytes as usize;
        let mut r = Ring::new(60 * SECOND, len);
        let mut c = r.cursor(0, true).unwrap();
        for t in 0..60 {
            r.push_picture(&picture(t * SECOND, SECOND, len, true), &budget).unwrap();
        }
        r.keep(5 * SECOND);
        assert_eq!(r.push_picture(&picture(60 * SECOND, SECOND, len, true), &budget), Ok(()));
        assert_eq!(r.times(), (56..61).map(|t| t * SECOND).collect::<Vec<_>>());
        assert_eq!(r.after(&mut c, 10, len).err(), Some(ReadError::Overrun));
    }

    #[test]
    fn impossible_times_are_refused() {
        let budget = Budget::new(1_000, 15);
        let mut r = Ring::new(5 * SECOND, 64);
        r.push_picture(&picture(0, 1, 4, true), &budget).unwrap();
        for (time, duration) in [(-1, 1), (1, -1), (1, GAP + 1), (i64::MAX, 1), (i64::MIN, 0)] {
            let p = picture(time, duration, 4, true);
            assert_eq!(r.push_picture(&p, &budget), Err(PictureError::Malformed));
        }
        assert_eq!(r.times(), [0]);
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

    #[test]
    fn sequence_numbers_follow_every_way_a_packet_goes() {
        let mut r = Ring::new(10, 64);
        for t in (0..40).chain(2 * GAP..2 * GAP + 40) {
            r.push(&p(t, t % 5 == 0));
            assert_eq!(r.next_sequence - r.first_sequence, r.packets.len() as u64);
        }
        assert_eq!(r.next_sequence, 80);
    }

    #[test]
    fn packets_at_the_same_time_are_each_read_once() {
        let mut r = Ring::new(100, 64);
        let same = |byte: u8| Packet {
            data: [byte; 4].into(),
            time: 5,
            duration: 1,
            key: true,
        };
        r.push(&same(1));
        r.push(&same(2));
        let mut c = r.cursor(5, true).unwrap();
        let first = r.after(&mut c, 10, 100).unwrap();
        assert_eq!(first.iter().map(Kept::data).collect::<Vec<_>>(), [[1; 4], [2; 4]]);
        assert!(r.after(&mut c, 10, 100).unwrap().is_empty());
        r.push(&same(3));
        let second = r.after(&mut c, 10, 100).unwrap();
        assert_eq!(second.iter().map(Kept::data).collect::<Vec<_>>(), [[3; 4]]);
        assert!(r.after(&mut c, 10, 100).unwrap().is_empty());
    }

    #[test]
    fn bounded_reads_follow_one_another_while_the_ring_rolls() {
        let mut r = Ring::new(10, 64);
        let mut c = r.cursor(0, true).unwrap();
        let mut read = vec![];
        for t in 0..100 {
            r.push(&p(t, t % 5 == 0));
            if t % 3 == 2 {
                loop {
                    let packets = r.after(&mut c, 2, 100).unwrap();
                    assert!(packets.len() <= 2);
                    if packets.is_empty() {
                        break;
                    }
                    assert!(packets.iter().all(|k| k.data() == [k.time() as u8; 4]));
                    read.extend(times(&packets));
                }
            }
        }
        assert_eq!(read, (0..99).collect::<Vec<_>>());
        assert!(r.first_sequence > 0);
    }

    #[test]
    fn a_cursor_starts_at_or_after_the_start() {
        let mut r = Ring::new(100, 64);
        for t in 0..20 {
            r.push(&p(t, t % 5 == 0));
        }
        for (start, key, first) in [(12, true, 15), (15, true, 15), (12, false, 12), (-5, true, 0)] {
            let mut c = r.cursor(start, key).unwrap();
            assert_eq!(times(&r.after(&mut c, 1, 100).unwrap()), [first]);
        }
        // Only the first packet has to be a key packet
        let mut c = r.cursor(12, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), (15..20).collect::<Vec<_>>());
    }

    #[test]
    fn a_cursor_waits_for_its_start_and_its_key() {
        let mut r = Ring::new(100, 64);
        r.push(&p(0, true));
        let mut c = r.cursor(3, true).unwrap();
        let mut any = r.cursor(3, false).unwrap();
        for (t, k) in [(1, false), (2, true), (3, false), (4, false), (5, true), (6, false)] {
            r.push(&p(t, k));
        }
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), [5, 6]);
        assert_eq!(times(&r.after(&mut any, 100, 1000).unwrap()), [3, 4, 5, 6]);
    }

    #[test]
    fn skipped_packets_count() {
        let mut r = Ring::new(100, 64);
        let mut c = r.cursor(0, true).unwrap();
        for t in 0..7 {
            r.push(&p(t, t == 5));
        }
        assert!(r.after(&mut c, 3, 100).unwrap().is_empty());
        assert_eq!(c.next, 3);
        assert_eq!(times(&r.after(&mut c, 3, 100).unwrap()), [5]);
        assert_eq!(times(&r.after(&mut c, 3, 100).unwrap()), [6]);
    }

    #[test]
    fn a_packet_that_does_not_fit_waits_for_the_next_read() {
        let mut r = Ring::new(100, 64);
        for (t, len) in [(0, 4), (1, 4), (2, 6), (3, 0), (4, 10)] {
            r.push(&sized(t, len));
        }
        let mut c = r.cursor(0, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 10).unwrap()), [0, 1]);
        assert_eq!(times(&r.after(&mut c, 100, 10).unwrap()), [2, 3]);
        assert_eq!(times(&r.after(&mut c, 100, 10).unwrap()), [4]);
        assert!(r.after(&mut c, 100, 10).unwrap().is_empty());
    }

    #[test]
    fn a_packet_over_the_limit_is_an_error_and_stays_unread() {
        let mut r = Ring::new(100, 64);
        r.push(&sized(0, 4));
        r.push(&sized(1, 11));
        let mut c = r.cursor(0, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 10).unwrap()), [0]);
        let before = c;
        assert_eq!(r.after(&mut c, 100, 10).err(), Some(ReadError::PacketTooLarge));
        assert_eq!(c, before);
        assert_eq!(times(&r.after(&mut c, 100, 11).unwrap()), [1]);
    }

    #[test]
    fn wrong_limits_and_cursors_are_refused() {
        let mut r = Ring::new(100, 64);
        r.push(&p(0, true));
        let mut c = r.cursor(0, true).unwrap();
        let before = c;
        assert_eq!(r.after(&mut c, 0, 10).err(), Some(ReadError::InvalidLimit));
        assert_eq!(r.after(&mut c, 10, 0).err(), Some(ReadError::InvalidLimit));
        assert_eq!(c, before);
        r.after(&mut c, 10, 10).unwrap();
        let other = Ring::new(100, 64);
        assert_eq!(other.after(&mut c, 10, 10).err(), Some(ReadError::InvalidCursor));
    }

    #[test]
    fn dropped_packets_are_never_passed_over_in_silence() {
        let mut r = Ring::new(3, 64);
        let mut c = r.cursor(0, true).unwrap();
        for t in 0..10 {
            r.push(&p(t, true));
        }
        let before = c;
        assert_eq!(r.after(&mut c, 100, 1000).err(), Some(ReadError::Overrun));
        assert_eq!(c, before);
        assert_eq!(r.times(), [7, 8, 9]);
        assert_eq!(r.cursor(6, true), Err(ReadError::Overrun));
        let mut c = r.cursor(7, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), [7, 8, 9]);
    }

    #[test]
    fn a_long_gap_ends_a_read_even_with_nothing_unread() {
        let mut r = Ring::new(100 * GAP, 64);
        r.push(&p(0, true));
        let mut behind = r.cursor(0, true).unwrap();
        let mut c = behind;
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), [0]);
        r.push(&p(GAP + 2, true));
        assert_eq!(r.times(), [GAP + 2]);
        let before = c;
        assert_eq!(r.after(&mut c, 100, 1000).err(), Some(ReadError::Discontinuity));
        assert_eq!(c, before);
        assert_eq!(r.after(&mut behind, 100, 1000).err(), Some(ReadError::Overrun));
    }

    #[test]
    fn a_gap_that_the_ring_keeps_is_no_break() {
        let mut r = Ring::new(100 * GAP, 64);
        r.push(&p(0, true));
        r.push(&p(GAP + 1, true));
        let mut c = r.cursor(0, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), [0, GAP + 1]);
    }

    #[test]
    fn time_that_goes_backward_ends_a_read() {
        let mut r = Ring::new(100, 64);
        for t in [5, 6, 4] {
            r.push(&p(t, true));
        }
        let mut c = r.cursor(5, true).unwrap();
        assert_eq!(times(&r.after(&mut c, 100, 1000).unwrap()), [5, 6]);
        let before = c;
        assert_eq!(r.after(&mut c, 100, 1000).err(), Some(ReadError::Discontinuity));
        assert_eq!(c, before);
    }

    #[test]
    fn reading_changes_nothing_for_a_clip() {
        let mut read = Ring::new(10, 64);
        let mut plain = Ring::new(10, 64);
        let mut c = read.cursor(0, true).unwrap();
        let clip = |r: &Ring, start| {
            let packets = r.since(start);
            packets.iter().map(|k| (k.time(), k.key(), k.data().to_vec())).collect::<Vec<_>>()
        };
        for t in 0..50 {
            read.push(&p(t, t % 5 == 0));
            plain.push(&p(t, t % 5 == 0));
            assert_eq!(times(&read.after(&mut c, 10, 100).unwrap()), [t]);
            assert_eq!(read.times(), plain.times());
            for start in [0, t - 7, t] {
                assert_eq!(clip(&read, start), clip(&plain, start));
            }
        }
    }
}
