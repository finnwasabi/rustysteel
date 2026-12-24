//! Runs the VALORANT detector over recorded clips and prints what it finds, to check it against labels.
//! `detect <cache folder> <clip>...`: the looked at part of each clip is kept in the cache, so later runs are quick.
#![allow(dead_code)]
#[path = "../src/clock.rs"]
mod clock;
#[path = "../src/events.rs"]
mod events;
#[path = "../src/valorant.rs"]
mod valorant;

use clock::SECOND;
use std::{fs, path::Path};
use valorant::{View, HEIGHT, LEFT, RATE};
use windows::{
    core::{Result, HSTRING},
    Win32::{Media::MediaFoundation::*, System::Com::*},
};

/// Decodes a clip and gives the wanted part of some pictures as B, G, R, X at 1080p.
fn decode(path: &Path, mut each: impl FnMut(&[u8])) -> Result<()> {
    // SAFETY: plain Media Foundation calls on objects owned here, buffers stay locked while they are read.
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
        let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(video, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        r.SetCurrentMediaType(video, None, &t)?;
        let mut next = 0;
        let mut out = vec![];
        loop {
            let (mut flags, mut time, mut s) = (0, 0, None);
            r.ReadSample(video, 0, None, Some(&mut flags), Some(&mut time), Some(&mut s))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
            let Some(s) = s else { continue };
            if time < next {
                continue;
            }
            next += SECOND / RATE;
            let size = r.GetCurrentMediaType(video)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            let b = s.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut n))?;
            let nv = std::slice::from_raw_parts(p, n as usize);
            out.clear();
            for y in 0..HEIGHT as usize {
                for x in 960 - LEFT as usize..1920 {
                    let l = (nv[y * w + x] as f32 - 16.0) * 1.164;
                    let c = w * h + y / 2 * w + x / 2 * 2;
                    let (u, v) = (nv[c] as f32 - 128.0, nv[c + 1] as f32 - 128.0);
                    out.extend([l + 2.112 * u, l - 0.213 * u - 0.533 * v, l + 1.793 * v].map(|c| c.clamp(0.0, 255.0) as u8));
                }
            }
            b.Unlock()?;
            each(&out);
        }
    }
}

fn main() {
    // SAFETY: once, before anything else.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = std::env::var("VERBOSE").is_ok();
    let width = 960 + LEFT as usize;
    for (i, clip) in args[1..].iter().enumerate() {
        let clip = Path::new(clip);
        let kept = Path::new(&args[0]).join(clip.with_extension("rgb").file_name().unwrap());
        if !kept.exists() {
            use std::io::Write;
            let mut f = std::io::BufWriter::new(fs::File::create(kept.with_extension("part")).unwrap());
            decode(clip, |p| f.write_all(p).unwrap()).unwrap();
            f.into_inner().unwrap();
            fs::rename(kept.with_extension("part"), &kept).unwrap();
        }
        let all = fs::read(&kept).unwrap();
        let mut watch = valorant::Watch::default();
        let mut spent = std::time::Duration::ZERO;
        let mut looks = 0;
        println!("clip {i} {}", clip.file_stem().unwrap().to_string_lossy());
        for (n, rgb) in all.chunks_exact(width * HEIGHT as usize * 3).enumerate() {
            let picture: Vec<u8> = rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 0]).collect();
            let time = n as i64 * SECOND / RATE;
            let view = View {
                data: &picture,
                stride: width * 4,
                width,
                soft: 0,
            };
            let start = std::time::Instant::now();
            let seen = view.read();
            let events = watch.look(time, &seen);
            spent += start.elapsed();
            looks += 1;
            if verbose {
                println!(
                    "  {:.2} {:?} died {} allies {:?} scores {:?}",
                    n as f64 / RATE as f64,
                    seen.kills,
                    seen.died,
                    seen.allies,
                    seen.scores.each_ref().map(|s| s.is_some())
                );
            }
            for e in events {
                println!("  {:.2} {:?}", time as f64 / SECOND as f64, e.kind);
            }
        }
        eprintln!("{:?} a look", spent / looks.max(1));
    }
}
