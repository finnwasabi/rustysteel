//! The little of H.264 that is needed to put new pictures in front of old ones without encoding the old ones again.
use crate::mp4::{self, make};
use std::io;
use windows::Win32::Media::MediaFoundation::{IMFMediaType, MF_MT_MPEG_SEQUENCE_HEADER};

const SPS: u8 = 7;
const PPS: u8 = 8;
/// Zeros that only keep the bitrate up
const FILLER: u8 = 12;

/// Parameters of a stream: sequence and picture
#[derive(Debug, Clone, PartialEq)]
pub struct Sets {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

/// What an encoder puts out: units divided by 00 00 01
pub fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = vec![];
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends = starts.iter().skip(1).map(|s| s - 3).chain([data.len()]);
    starts
        .iter()
        .zip(ends)
        .map(|(s, e)| {
            let u = &data[*s..e];
            &u[..u.len() - u.iter().rev().take_while(|b| **b == 0).count()]
        })
        .filter(|u| !u.is_empty())
        .collect()
}

impl Sets {
    /// From the first picture of an encoder
    pub fn of_stream(data: &[u8]) -> Option<Self> {
        let all = units(data);
        let get = |kind| all.iter().find(|u| u[0] & 31 == kind).map(|u| u.to_vec());
        Some(Self {
            sps: get(SPS)?,
            pps: get(PPS)?,
        })
    }

    /// What a recording encoder says before its first picture
    pub(crate) fn of_kind(kind: &IMFMediaType) -> Option<Self> {
        // SAFETY: the buffer has the length that is asked for first.
        let head = unsafe {
            let mut head = vec![0; kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).ok()? as usize];
            kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut head, None).ok()?;
            head
        };
        Self::of_stream(&head)
    }

    /// From the format of a track. `None` when it is not plain H.264 with one set of each and 4 byte lengths.
    pub fn of_entry(entry: &[u8]) -> Option<Self> {
        if entry.get(4..8)? != b"avc1" {
            return None;
        }
        let c = mp4::boxes(entry.get(86..)?).find(|b| &b.0 == b"avcC")?.1;
        if c.get(4)? & 3 != 3 || c.get(5)? & 31 != 1 {
            return None;
        }
        let n = u16::from_be_bytes([*c.get(6)?, *c.get(7)?]) as usize;
        let sps = c.get(8..8 + n)?.to_vec();
        let c = c.get(8 + n..)?;
        if *c.first()? != 1 {
            return None;
        }
        let n = u16::from_be_bytes([*c.get(1)?, *c.get(2)?]) as usize;
        Some(Self {
            sps,
            pps: c.get(3..3 + n)?.to_vec(),
        })
    }

    /// Whether pictures made with `other` mean the same when a decoder was set up with these.
    pub fn suit(&self, other: &Self) -> bool {
        let same = |s: &Self| Some((header(&s.sps)?, s.pps.clone()));
        same(self).is_some() && same(self) == same(other)
    }

    /// The format box of a track of an MP4 file, with BT.709 colours
    pub fn entry(&self, (w, h): (u32, u32)) -> Vec<u8> {
        make(b"avc1", |b| {
            b.extend([0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 16]);
            b.extend((w as u16).to_be_bytes());
            b.extend((h as u16).to_be_bytes());
            b.extend([0, 0x48, 0, 0, 0, 0x48, 0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 32]);
            b.extend([0, 24, 0xff, 0xff]);
            b.extend(make(b"avcC", |b| {
                b.extend([1, self.sps[1], self.sps[2], self.sps[3], 0xff, 0xe1]);
                b.extend((self.sps.len() as u16).to_be_bytes());
                b.extend(&self.sps);
                b.push(1);
                b.extend((self.pps.len() as u16).to_be_bytes());
                b.extend(&self.pps);
                if ![66, 77, 88].contains(&self.sps[1]) {
                    b.extend([0xfd, 0xf8, 0xf8, 0]); // 4:2:0, 8 bits
                }
            }));
            b.extend(make(b"colr", |b| b.extend(b"nclx\0\x01\0\x01\0\x01\0")));
        })
    }
}

/// The part of the sequence parameters that the pictures depend on: everything up to the size and the cropping.
/// What follows only describes colour and timing.
fn header(sps: &[u8]) -> Option<Vec<u32>> {
    let mut b = Bits::new(sps.get(1..)?);
    let profile = b.bits(8)?;
    b.bits(16)?; // flags and level, a hint for the size of buffers
    let mut all = vec![profile, b.golomb()?];
    if [100, 110, 122, 244, 44, 83, 86, 118, 128].contains(&profile) {
        let format = b.golomb()?;
        all.extend([format, b.golomb()?, b.golomb()?, b.bits(1)?]);
        if format != 1 || b.bits(1)? != 0 {
            return None; // not 4:2:0, or with scaling lists
        }
    }
    all.push(b.golomb()?);
    let order = b.golomb()?;
    all.push(order);
    match order {
        0 => all.push(b.golomb()?),
        2 => {}
        _ => return None,
    }
    // References, gaps, width, height
    all.extend([b.golomb()?, b.bits(1)?, b.golomb()?, b.golomb()?]);
    let frames_only = b.bits(1)?;
    if frames_only != 1 {
        return None;
    }
    all.push(b.bits(1)?);
    if b.bits(1)? == 1 {
        for _ in 0..4 {
            all.push(b.golomb()?);
        }
    } else {
        all.extend([0; 4]);
    }
    Some(all)
}

/// A unit without the 03 that is put after two zeros
pub(crate) fn plain(unit: &[u8]) -> Vec<u8> {
    let mut data: Vec<u8> = Vec::with_capacity(unit.len());
    let mut zeros = 0;
    for b in unit {
        if zeros >= 2 && *b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if *b == 0 { zeros + 1 } else { 0 };
        data.push(*b);
    }
    data
}

/// Bits of such a unit
struct Bits {
    data: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(unit: &[u8]) -> Self {
        Self { data: plain(unit), at: 0 }
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| {
            let bit = self.data.get(self.at / 8)? >> (7 - self.at % 8) & 1;
            self.at += 1;
            Some(v << 1 | bit as u32)
        })
    }

    fn golomb(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bits(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
}

/// From the form an encoder puts out to the one in MP4 files, where the parameters are in the header of the file
pub fn to_mp4(data: &[u8]) -> io::Result<Vec<u8>> {
    lengths(data, |u| ![SPS, PPS, FILLER].contains(&(u[0] & 31)))
}

/// The units that are wanted, each behind its length
pub(crate) fn lengths(data: &[u8], wanted: impl Fn(&[u8]) -> bool) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() + 16);
    for u in units(data).into_iter().filter(|u| wanted(u)) {
        out.extend((u.len() as u32).to_be_bytes());
        out.extend(u);
    }
    if out.is_empty() {
        return Err(io::Error::other("the encoder gave an empty picture"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parameters of 1920x1080, High and Main, as the encoder of an AMD card writes them
    const PPS: &[u8] = &[0x68, 0xee, 0x3c, 0x80];

    /// Writes the sequence parameters bit by bit.
    fn sps(profile: u32, references: u32, crop: u32, level: u8) -> Vec<u8> {
        let mut bits = String::new();
        let golomb = |v: u32| {
            let b = format!("{:b}", v + 1);
            "0".repeat(b.len() - 1) + &b
        };
        bits += &golomb(0);
        if profile == 100 {
            bits += &(golomb(1) + &golomb(0) + &golomb(0) + "0" + "0");
        }
        bits += &(golomb(0) + &golomb(0) + &golomb(1) + &golomb(references) + "0" + &golomb(119) + &golomb(67) + "1" + "1" + "1");
        bits += &(golomb(0) + &golomb(0) + &golomb(0) + &golomb(crop) + "0" + "1");
        while !bits.len().is_multiple_of(8) {
            bits += "0";
        }
        let mut out = vec![0x67, profile as u8, 4, level];
        out.extend((0..bits.len() / 8).map(|i| u8::from_str_radix(&bits[i * 8..i * 8 + 8], 2).unwrap()));
        out
    }

    #[test]
    fn only_streams_of_the_same_kind_are_joined() {
        let set = |sps| Sets { sps, pps: PPS.to_vec() };
        for profile in [77, 100] {
            let a = set(sps(profile, 4, 4, 42));
            assert!(a.suit(&set(sps(profile, 4, 4, 51))), "the level does not matter");
            assert!(!a.suit(&set(sps(profile, 2, 4, 42))));
            assert!(!a.suit(&set(sps(profile, 4, 0, 42))));
            assert!(!a.suit(&set(sps(177 - profile, 4, 4, 42))));
            let mut other = a.clone();
            other.pps[1] ^= 1;
            assert!(!a.suit(&other));
            assert_eq!(Sets::of_entry(&a.entry((1920, 1080))), Some(a));
        }
        assert!(!set(vec![0x67]).suit(&set(vec![0x67])));
    }

    #[test]
    fn units_become_packets() {
        let stream = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 9, 0, 0, 3, 1, 0, 0, 1, 12, 255,
        ];
        assert_eq!(units(&stream).len(), 4);
        assert_eq!(to_mp4(&stream).unwrap(), [0, 0, 0, 6, 0x65, 9, 0, 0, 3, 1]);
        let s = Sets::of_stream(&stream).unwrap();
        assert_eq!((s.sps, s.pps), (vec![0x67, 1, 2], vec![0x68, 3]));
        assert!(to_mp4(&[]).is_err());
    }
}
