//! The sounds of the soundboard. Each is kept as a plain copy of its own, so that it starts the moment its key is pressed, needs no
//! decoder in the main process, and is still there when the file it came from is gone.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const RATE: u32 = 48_000;
/// Longest sound in seconds
pub const LONGEST: usize = 300;
const HEAD: usize = 44;

/// The copy of a sound. `None` for a name that is none of ours, because it comes from a settings file.
pub fn path(dir: &Path, id: &str) -> Option<PathBuf> {
    let ours = !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    ours.then(|| dir.join("sounds").join(format!("{id}.wav")))
}

/// Writes 16 bit stereo at 48 kHz.
pub fn write(path: &Path, sound: &[[i16; 2]]) -> io::Result<()> {
    let bytes = sound.len() as u32 * 4;
    let mut out = Vec::with_capacity(HEAD + bytes as usize);
    out.extend(b"RIFF");
    out.extend((bytes + 36).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(2u16.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 4).to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(sound.as_flattened().iter().flat_map(|v| v.to_le_bytes()));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    crate::write(path, &out)
}

/// Reads a file from `write`.
pub fn read(path: &Path) -> io::Result<Vec<[i16; 2]>> {
    let data = fs::read(path)?;
    if data.len() < HEAD || !data.starts_with(b"RIFF") || &data[36..40] != b"data" {
        return Err(io::Error::other("not a sound of the soundboard"));
    }
    let two = |b: &[u8]| i16::from_le_bytes([b[0], b[1]]);
    Ok(data[HEAD..].as_chunks::<4>().0.iter().map(|b| [two(&b[..2]), two(&b[2..])]).collect())
}

/// Gain that makes a sound as loud as the others: the loudest parts to -18 dB, but no peak above -1 dB.
pub fn even(sound: &[[i16; 2]]) -> f32 {
    let one = |v: i16| v as f64 / 32768.0;
    let part = |c: &[[i16; 2]]| c.iter().flatten().map(|v| one(*v).powi(2)).sum::<f64>() / (c.len() * 2) as f64;
    let mut parts: Vec<f64> = sound.chunks(RATE as usize / 10).map(part).collect();
    parts.sort_by(|a, b| b.total_cmp(a));
    // Pauses must not count, and one short bang must not either.
    let loud = &parts[..parts.len().div_ceil(3)];
    let level = (loud.iter().sum::<f64>() / loud.len().max(1) as f64).sqrt();
    let peak = sound.iter().flatten().map(|v| one(*v).abs()).fold(0.0, f64::max);
    if peak < 1e-4 {
        return 1.0;
    }
    (0.126 / level).min(0.89 / peak).clamp(0.05, 16.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_comes_back_as_it_was() {
        let dir = std::env::temp_dir().join(format!("rustysteel-board-{}", std::process::id()));
        let p = path(&dir, "0a1f").unwrap();
        let sound = [[1, -2], [i16::MAX, i16::MIN], [0, 300]];
        write(&p, &sound).unwrap();
        assert_eq!(read(&p).unwrap(), sound);
        fs::write(&p, b"RIFF").unwrap();
        assert!(read(&p).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_our_names_become_files() {
        for bad in ["", "..", "a/b", "c:x", "nul.", "g1", &"a".repeat(33)] {
            assert!(path(Path::new("x"), bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn loud_and_quiet_sounds_end_up_alike() {
        let tone = |top: f64, pause: usize| {
            let wave = (0..48_000).map(move |i| [(top * (i as f64 * 0.06).sin()) as i16; 2]);
            wave.chain(std::iter::repeat_n([0; 2], pause)).collect::<Vec<_>>()
        };
        let level = |s: &[[i16; 2]]| {
            let r = s[..48_000].iter().map(|v| (v[0] as f64 / 32768.0).powi(2)).sum::<f64>() / 48_000.0;
            20.0 * (r.sqrt() * even(s) as f64).log10()
        };
        for s in [tone(30_000.0, 0), tone(3_000.0, 0), tone(3_000.0, 40_000)] {
            assert!((level(&s) + 18.0).abs() < 0.5, "{}", level(&s));
        }
        // A single click has nothing to be made louder without breaking.
        let mut click = vec![[0i16; 2]; 48_000];
        click[100] = [32_000; 2];
        assert!(even(&click) <= 0.92);
        assert_eq!((even(&[]), even(&[[0; 2]; 10])), (1.0, 1.0));
    }
}
