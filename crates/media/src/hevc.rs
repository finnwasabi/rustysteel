//! The little of HEVC that a file has to know.
use crate::{h264, mp4::make};
use std::io;

/// Parameters of the video, the sequence and the pictures
const SETS: [u8; 3] = [32, 33, 34];
/// Marks between pictures, and zeros that only keep the bitrate up
const EMPTY: [u8; 2] = [35, 38];

fn kind(unit: &[u8]) -> u8 {
    unit[0] >> 1 & 63
}

/// The parameters of a stream, each as the encoder wrote it
#[derive(Debug, Clone, PartialEq)]
pub struct Sets([Vec<u8>; 3]);

impl Sets {
    /// From the first picture of an encoder, or from what it says before
    pub fn of_stream(data: &[u8]) -> Option<Self> {
        let all = h264::units(data);
        let get = |k| all.iter().find(|u| kind(u) == k).map(|u| u.to_vec());
        let sets = Self([get(SETS[0])?, get(SETS[1])?, get(SETS[2])?]);
        (h264::plain(&sets.0[1]).len() >= 15).then_some(sets)
    }

    /// The format box of a track of an MP4 file, for 8 bit pictures with BT.709 colours
    pub fn entry(&self, (w, h): (u32, u32)) -> Vec<u8> {
        // Two bytes of the unit, one with the number of layers, then profile, features and level
        let sps = h264::plain(&self.0[1]);
        let (layers, profile) = (sps[2] >> 1 & 7, &sps[3..15]);
        make(b"hvc1", |b| {
            b.extend([0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 16]);
            b.extend((w as u16).to_be_bytes());
            b.extend((h as u16).to_be_bytes());
            b.extend([0, 0x48, 0, 0, 0, 0x48, 0, 0, 0, 0, 0, 0, 0, 1]);
            b.extend([0; 32]);
            b.extend([0, 24, 0xff, 0xff]);
            b.extend(make(b"hvcC", |b| {
                b.push(1);
                b.extend(profile);
                // Nothing said of slices, 4:2:0, 8 bits, no rate, lengths of 4 bytes
                b.extend([0xf0, 0, 0xfc, 0xfd, 0xf8, 0xf8, 0, 0, (layers + 1) << 3 | (sps[2] & 1) << 2 | 3]);
                b.push(3);
                for (k, set) in SETS.iter().zip(&self.0) {
                    b.extend([0x80 | k, 0, 1]);
                    b.extend((set.len() as u16).to_be_bytes());
                    b.extend(set);
                }
            }));
            b.extend(make(b"colr", |b| b.extend(b"nclx\0\x01\0\x01\0\x01\0")));
        })
    }
}

/// From the form an encoder puts out to the one in MP4 files, where the parameters are in the header of the file
pub fn to_mp4(data: &[u8]) -> io::Result<Vec<u8>> {
    h264::lengths(data, |u| !SETS.contains(&kind(u)) && !EMPTY.contains(&kind(u)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VPS: [u8; 6] = [0x40, 1, 0x0c, 1, 0xff, 0xff];
    // Main profile, level 4.1. The third zero in a row has a 3 in front of it.
    const SPS: [u8; 20] = [0x42, 1, 1, 1, 0x60, 0, 0, 3, 0, 0xb0, 0, 0, 3, 0, 0, 3, 0, 123, 0xa0, 2];
    const PPS: [u8; 4] = [0x44, 1, 0xc0, 0x71];

    fn stream(units: &[&[u8]]) -> Vec<u8> {
        units.iter().flat_map(|u| [&[0, 0, 0, 1], *u].concat()).collect()
    }

    #[test]
    fn the_format_says_what_the_stream_says() {
        let key = [0x26, 1, 0xaf, 9];
        let data = stream(&[&VPS, &SPS, &PPS, &key]);
        let entry = Sets::of_stream(&data).unwrap().entry((1920, 1080));
        assert_eq!(entry.len(), u32::from_be_bytes(entry[..4].try_into().unwrap()) as usize);
        assert_eq!(&entry[4..8], b"hvc1");
        let at = entry.windows(4).position(|w| w == b"hvcC").unwrap() + 4;
        assert_eq!(entry[at..at + 2], [1, 1]); // version and profile
        assert_eq!(entry[at + 12], 123); // level
        assert_eq!(entry[at + 21] & 3, 3); // lengths of 4 bytes
        assert_eq!(entry[at + 22], 3);
        assert!([&VPS[..], &SPS, &PPS].iter().all(|s| entry.windows(s.len()).any(|w| w == *s)));
        assert_eq!(to_mp4(&data).unwrap(), [&[0, 0, 0, 4], &key[..]].concat());
    }

    #[test]
    fn half_a_header_is_none() {
        assert_eq!(Sets::of_stream(&stream(&[&VPS, &SPS])), None);
        assert_eq!(Sets::of_stream(&stream(&[&VPS, &SPS[..9], &PPS])), None);
        assert_eq!(Sets::of_stream(&[]), None);
    }
}
