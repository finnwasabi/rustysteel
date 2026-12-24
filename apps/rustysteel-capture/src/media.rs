//! Media Foundation helpers and the MP4 writer. Packets are copied into the file, never encoded again.
use crate::{clock, ring::Packet};
use rustysteel_media::mf::{address, sample};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{core::Result, Win32::Media::MediaFoundation::*};

pub struct Type(pub IMFMediaType);
// SAFETY: media types are free threaded, and nobody changes them once they are built.
unsafe impl Send for Type {}
// SAFETY: as above.
unsafe impl Sync for Type {}

/// Bytes that may wait in the writer
const QUEUE: u32 = 256 << 20;

/// Waits while the disk is behind, or a long clip would be in memory twice. The brake of the writer itself is off, because it
/// waits for ever for a track that has a hole. False when the queue does not get shorter, so that waiting is no use.
unsafe fn catch_up(w: &IMFSinkWriter) -> bool {
    let queued = || {
        let mut s = MF_SINK_WRITER_STATISTICS {
            cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
            ..Default::default()
        };
        w.GetStatistics(MF_SINK_WRITER_ALL_STREAMS.0, &mut s).map_or(0, |_| s.dwByteCountQueued)
    };
    let (mut least, mut since) = (u32::MAX, Instant::now());
    loop {
        let now = queued();
        if now < QUEUE {
            return true;
        }
        if now < least {
            (least, since) = (now, Instant::now());
        } else if since.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The first track is the video and sets where the clip starts. Returns the length in seconds.
pub fn write_mp4(path: &Path, tracks: &[(Arc<Type>, Vec<Packet>)]) -> Result<f64> {
    let start = tracks
        .first()
        .and_then(|t| t.1.first())
        .map(|p| p.time)
        .ok_or_else(|| windows::core::Error::from(MF_E_NOT_FOUND))?;
    let end = tracks[0].1.last().map_or(start, Packet::end);
    // SAFETY: plain Media Foundation calls on objects owned here.
    unsafe {
        let mut attr = None;
        MFCreateAttributes(&mut attr, 1)?;
        if let Some(a) = &attr {
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        }
        let w = MFCreateSinkWriterFromURL(&address(path), None, attr.as_ref())?;
        let mut all: Vec<(u32, &Packet)> = vec![];
        for (ty, packets) in tracks {
            // Same type in and out means the packets go through untouched.
            let s = w.AddStream(&ty.0)?;
            w.SetInputMediaType(s, &ty.0, None)?;
            all.extend(
                packets
                    .iter()
                    .filter(|p| p.time + p.duration / 2 >= start && p.time < end)
                    .map(|p| (s, p)),
            );
        }
        all.sort_by_key(|(_, p)| p.time);
        w.BeginWriting()?;
        let mut brake = true;
        for (s, p) in all {
            if p.key && brake {
                brake = catch_up(&w);
            }
            let m = sample(&p.data, (p.time - start).max(0), p.duration)?;
            if p.key {
                m.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            w.WriteSample(s, &m)?;
        }
        w.Finalize()?;
    }
    Ok((end - start) as f64 / clock::SECOND as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustysteel_media::{gpu, mf, mp4::Mp4, sound};
    use windows::Win32::System::{
        Com::{CoInitializeEx, COINIT_MULTITHREADED},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };

    /// What an encoder says of pictures of 1920x1080, four a second
    fn kind() -> IMFMediaType {
        // SAFETY: setup of this thread and plain Media Foundation calls.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
            let t = MFCreateMediaType().unwrap();
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video).unwrap();
            t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264).unwrap();
            t.SetUINT64(&MF_MT_FRAME_SIZE, 1920 << 32 | 1080).unwrap();
            t.SetUINT64(&MF_MT_FRAME_RATE, 4 << 32 | 1).unwrap();
            let head = [
                0, 0, 0, 1, 0x67, 0x64, 0, 0x28, 0xac, 0xd9, 0x40, 0x78, 0x02, 0x27, 0xe5, 0x84, 0, 0, 3, 0, 4, 0, 0, 3, 0, 0xf0, 0x3c, 0x60, 0xc6,
                0x58, 0, 0, 0, 1, 0x68, 0xeb, 0xe3, 0xcb, 0x22, 0xc0,
            ];
            t.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &head).unwrap();
            t
        }
    }

    /// Written, and opened by everything that reads clips
    #[test]
    fn a_clip_deep_in_folders() {
        let picture = kind();
        let part = clock::SECOND / 4;
        let pictures = (0..8).map(|i| mf::Packet {
            data: [0, 0, 0, 1, 0x65, 0x55, 0x55, 0x55].into(),
            time: i * part,
            duration: part,
            key: true,
        });
        let (mut enc, sounds) = sound::AacEncoder::new(192).unwrap();
        let mut heard = vec![];
        for i in 0..200 {
            enc.encode(&[[0; 2]; 480], i * clock::SECOND / 100, |p| heard.push(p)).unwrap();
        }
        let top = std::env::temp_dir().join(format!("rustysteel-deep-{}", std::process::id()));
        let folder = top.join("a".repeat(120)).join("b".repeat(120));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Game 2026-12-24 00-01-30.mp4");
        assert!(path.as_os_str().len() > 260);
        write_mp4(&path, &[(Arc::new(Type(picture)), pictures.collect()), (Arc::new(Type(sounds)), heard)]).unwrap();
        assert_eq!(Mp4::open(&path).unwrap().picture().unwrap().packets.len(), 8);
        let music = sound::Music::open(&path).unwrap().all(1 << 20).unwrap();
        assert!(music.len() > 80_000, "{}", music.len());
        let (dev, _) = gpu::device().unwrap();
        gpu::Decoder::open(&path, &gpu::manager(&dev).unwrap()).unwrap();
        std::fs::remove_dir_all(top).unwrap();
    }

    /// Larger than 4 GB, as long clips can be, and still not in memory twice. Takes 5 GB of the disk for a while.
    #[test]
    #[ignore]
    fn a_very_large_clip() {
        const COUNT: i64 = 2300;
        let part = clock::SECOND / 4;
        let picture = kind();
        let mut data = vec![0x55; 2_000_000];
        data[..5].copy_from_slice(&[0, 0, 0, 1, 0x65]);
        let data: Arc<[u8]> = data.into();
        let pictures = (0..COUNT).map(|i| mf::Packet {
            data: data.clone(),
            time: i * part,
            duration: part,
            key: true,
        });
        let (mut enc, kind) = sound::AacEncoder::new(192).unwrap();
        let mut heard = vec![];
        for i in 0..COUNT * 25 {
            enc.encode(&[[0; 2]; 480], i * clock::SECOND / 100, |p| heard.push(p)).unwrap();
        }
        let path = std::env::temp_dir().join(format!("rustysteel-large-{}.mp4", std::process::id()));
        let began = Instant::now();
        let tracks = [(Arc::new(Type(picture)), pictures.collect()), (Arc::new(Type(kind)), heard)];
        let written = write_mp4(&path, &tracks);
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        // SAFETY: the size is that of the struct.
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut m, size_of_val(&m) as u32) }.unwrap();
        println!("{written:?} in {:?}, at most {} MB of memory", began.elapsed(), m.PeakPagefileUsage >> 20);
        let clip = Mp4::open(&path);
        let last = clip.as_ref().ok().and_then(|c| c.picture().ok()?.packets.last().cloned());
        let end = clip.as_ref().ok().zip(last.as_ref()).and_then(|(c, p)| c.bytes(p).ok());
        drop(clip);
        std::fs::remove_file(&path).unwrap();
        assert!(last.unwrap().offset > u32::MAX as u64);
        assert!(end.unwrap().ends_with(&[0x55; 100]));
        assert!(m.PeakPagefileUsage < 1 << 30);
    }
}
