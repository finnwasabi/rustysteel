//! The little of AV1 that an MP4 file needs: the format box, and packets without what only streams have.
use crate::mp4::make;
use std::io;

const SEQUENCE: u8 = 1;
const DELIMITER: u8 = 2;
const PADDING: u8 = 15;

/// The parts of a packet: their kind, and their bytes with the header. `None` when a length does not fit.
fn units(mut data: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut all = vec![];
    while let Some(head) = data.first() {
        let kind = head >> 3 & 15;
        let mut at = 1 + (head >> 2 & 1) as usize;
        let mut long = data.len().checked_sub(at)?;
        if head & 2 != 0 {
            long = 0;
            for i in 0..5 {
                let b = *data.get(at)?;
                at += 1;
                long |= ((b & 127) as usize) << (i * 7);
                if b & 128 == 0 {
                    break;
                }
            }
        }
        all.push((kind, data.get(..at + long)?));
        data = &data[at + long..];
    }
    Some(all)
}

/// What the header of a stream says
#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    unit: Vec<u8>,
    profile: u8,
    level: u8,
    high: u8,
    /// Of the pictures as they are stored. Some cards make them larger than they were asked to.
    pub size: (u32, u32),
}

impl Sequence {
    /// From the first packet of an encoder. `None` for what no encoder for plain video writes.
    pub fn of_stream(data: &[u8]) -> Option<Self> {
        let unit = units(data)?.into_iter().find(|u| u.0 == SEQUENCE)?.1;
        let start = 1 + (unit[0] >> 2 & 1) as usize;
        let length = if unit[0] & 2 != 0 {
            unit[start..].iter().position(|b| b & 128 == 0)? + 1
        } else {
            0
        };
        let mut b = Bits(unit.get(start + length..)?, 0);
        let profile = b.get(3)? as u8;
        // No still picture, and no short header
        if b.get(2)? & 1 == 1 {
            return None;
        }
        let mut model = false;
        if b.get(1)? == 1 {
            b.get(32)?; // units in a tick
            b.get(32)?; // ticks in a second
            if b.get(1)? == 1 {
                // How many ticks a picture is long
                let zeros = (0..32).position(|_| b.get(1) == Some(1))? as u32;
                b.get(zeros)?;
            }
            model = b.get(1)? == 1;
        }
        let delay = if model { b.get(5)? + 1 } else { 0 };
        if model {
            b.get(32)?;
            b.get(10)?;
        }
        let shown = b.get(1)? == 1;
        let mut first = None;
        for _ in 0..=b.get(5)? {
            b.get(12)?;
            let level = b.get(5)? as u8;
            let high = if level > 7 { b.get(1)? as u8 } else { 0 };
            if model && b.get(1)? == 1 {
                b.get(delay)?;
                b.get(delay)?;
                b.get(1)?;
            }
            if shown && b.get(1)? == 1 {
                b.get(4)?;
            }
            first.get_or_insert((level, high));
        }
        let (level, high) = first?;
        let (wide, tall) = (b.get(4)? + 1, b.get(4)? + 1);
        Some(Self {
            unit: unit.to_vec(),
            profile,
            level,
            high,
            size: (b.get(wide)? + 1, b.get(tall)? + 1),
        })
    }

    /// The format box of a track of an MP4 file: 4:2:0 with 8 bits, and BT.709 colours
    pub fn entry(&self) -> Vec<u8> {
        make(b"av01", |b| {
            b.extend([0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 16]);
            b.extend((self.size.0 as u16).to_be_bytes());
            b.extend((self.size.1 as u16).to_be_bytes());
            b.extend([0, 0x48, 0, 0, 0, 0x48, 0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 32]);
            b.extend([0, 24, 0xff, 0xff]);
            b.extend(make(b"av1C", |b| {
                b.extend([0x81, self.profile << 5 | self.level, self.high << 7 | 0b1100, 0]);
                b.extend(&self.unit);
            }));
            b.extend(make(b"colr", |b| b.extend(b"nclx\0\x01\0\x01\0\x01\0")));
        })
    }
}

/// Bits, and which one is next
struct Bits<'a>(&'a [u8], usize);

impl Bits<'_> {
    fn get(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| {
            let bit = self.0.get(self.1 / 8)? >> (7 - self.1 % 8) & 1;
            self.1 += 1;
            Some(v << 1 | bit as u32)
        })
    }
}

/// A packet of an encoder as MP4 files want it
pub fn to_mp4(data: &[u8]) -> io::Result<Vec<u8>> {
    let units = units(data).ok_or_else(|| io::Error::other("the encoder gave a broken picture"))?;
    let out: Vec<u8> = units
        .iter()
        .filter(|u| ![DELIMITER, PADDING].contains(&u.0))
        .flat_map(|u| u.1)
        .copied()
        .collect();
    if out.is_empty() {
        return Err(io::Error::other("the encoder gave an empty picture"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first header that the encoder of an AMD card writes for 1920x1088 at 60 frames per second, its length in two bytes
    const HEADER: &[u8] = &[
        0x0a, 0x98, 0, 4, 0, 0, 0, 4, 0, 0, 0, 0xf3, 0, 0, 9, 0x55, 0x77, 0xf8, 0x7f, 0xd0, 2, 0x7d, 0x10, 0x10, 0x10, 0x10, 0x40,
    ];

    #[test]
    fn the_header_is_read() {
        let stream = [&[0x12, 0], HEADER, &[0x32, 2, 7, 8]].concat();
        let s = Sequence::of_stream(&stream).unwrap();
        assert_eq!((s.profile, s.level, s.high, s.size), (0, 9, 0, (1920, 1088)));
        let entry = s.entry();
        assert_eq!(&entry[4..8], b"av01");
        assert_eq!(entry[32..36], [7, 128, 4, 64]);
        // As ffmpeg writes it for the same stream
        let at = entry.windows(4).position(|w| w == b"av1C").unwrap() + 4;
        assert_eq!(entry[at..at + 4], [0x81, 9, 0x0c, 0]);
        assert_eq!(&entry[at + 4..at + 4 + HEADER.len()], HEADER);
        for n in 0..HEADER.len() {
            assert_eq!(Sequence::of_stream(&HEADER[..n]), None, "cut off after {n}");
        }
    }

    #[test]
    fn packets_lose_what_only_streams_have() {
        let stream = [&[0x12, 0], HEADER, &[0x7a, 1, 0], &[0x32, 2, 7, 8]].concat();
        assert_eq!(to_mp4(&stream).unwrap(), [HEADER, &[0x32, 2, 7, 8]].concat());
        // The last part may leave its length out.
        assert_eq!(to_mp4(&[0x12, 0, 0x30, 7, 8]).unwrap(), [0x30, 7, 8]);
        assert!(to_mp4(&[0x12, 0]).is_err());
        assert!(to_mp4(&[0x32, 9, 7]).is_err());
        assert!(to_mp4(&[]).is_err());
    }
}
