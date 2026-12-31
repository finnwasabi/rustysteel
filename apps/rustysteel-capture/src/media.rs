//! Media Foundation helpers and the MP4 writer. Packets are copied into the file, never encoded again.
use crate::{audio, clock, ring::Kept};
use rustysteel_common::log;
use rustysteel_media::{
    av1::{self, Sequence},
    gpu::Codec,
    h264::{self, Sets},
    hevc,
    mf::{address, sample},
    mp4::{self, Kind, NewTrack, Writer},
    sound::aac_entry,
};
use std::{
    io,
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

/// Samples of a second of sound
const RATE: i64 = 48_000;
/// Bytes that may wait in the writer of Windows
const QUEUE: u32 = 64 << 20;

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

/// What the file has to say about a track in front of its packets
pub(crate) struct Head {
    pub(crate) codec: Codec,
    pub(crate) size: (u32, u32),
    pub(crate) entry: Vec<u8>,
}

impl Head {
    /// Nothing for pictures that only the writer of Windows can describe
    pub(crate) fn of(ty: &Type, first: &[u8]) -> Option<Self> {
        // SAFETY: the type is only read.
        let (kind, size, header) = unsafe {
            let mut header = vec![0; ty.0.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER).unwrap_or(0) as usize];
            let _ = ty.0.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None);
            (ty.0.GetGUID(&MF_MT_SUBTYPE).ok()?, ty.0.GetUINT64(&MF_MT_FRAME_SIZE).ok()?, header)
        };
        let size = ((size >> 32) as u32, size as u32);
        let (codec, entry) = if kind == MFVideoFormat_H264 {
            (Codec::H264, Sets::of_stream(first).or_else(|| Sets::of_stream(&header))?.entry(size))
        } else if kind == MFVideoFormat_HEVC {
            let sets = hevc::Sets::of_stream(first).or_else(|| hevc::Sets::of_stream(&header))?;
            (Codec::Hevc, sets.entry(size))
        } else if kind == MFVideoFormat_AV1 {
            (Codec::Av1, Sequence::of_stream(first)?.entry())
        } else {
            return None;
        };
        Some(Self { codec, size, entry })
    }
}

/// Ticks of a second for pictures
const TICKS: i64 = 90_000;

/// The first track is the video and sets where the clip starts. The others are sound, with the names that they get in the file.
/// Returns the length in seconds.
pub fn write_mp4(path: &Path, tracks: &[(Arc<Type>, Vec<Kept>)], names: &[&str]) -> io::Result<f64> {
    let (ty, picture) = tracks.first().ok_or(io::ErrorKind::NotFound)?;
    let (first, last) = picture.first().zip(picture.last()).ok_or(io::ErrorKind::NotFound)?;
    let (start, end) = (first.time(), last.end());
    match Head::of(ty, first.data()) {
        Some(head) => write(path, tracks, names, head, start, end)?,
        None => {
            write_by_windows(path, tracks, start, end)?;
            // The editor tells the tracks apart by these. The clip is fine without them.
            if let Err(e) = mp4::name_sounds(path, names) {
                log!("the sound tracks have no names: {e}");
            }
        }
    }
    Ok((end - start) as f64 / clock::SECOND as f64)
}

/// Straight to the disk, half a second at a time. Windows' own writer has most of the clip in memory once more.
fn write(path: &Path, tracks: &[(Arc<Type>, Vec<Kept>)], names: &[&str], head: Head, start: i64, end: i64) -> io::Result<()> {
    let sound = |p: &&Kept| p.end() > start && p.time() < end;
    let ticks = |time: i64, scale: i64| ((time - start) as i128 * scale as i128 / clock::SECOND as i128) as i64;
    let mut all: Vec<(usize, i64, &Kept)> = tracks[0].1.iter().map(|p| (0, TICKS, p)).collect();
    let mut heads = vec![NewTrack {
        kind: Kind::Picture,
        scale: TICKS as u32,
        entry: head.entry,
        name: "Video".into(),
        size: head.size,
        skip: 0,
        length: None,
    }];
    for ((_, packets), name) in tracks[1..].iter().zip(names) {
        let Some(first) = packets.iter().find(sound) else { continue };
        all.extend(packets.iter().filter(sound).map(|p| (heads.len(), RATE, p)));
        let skip = -ticks(first.time(), RATE);
        heads.push(NewTrack {
            kind: Kind::Sound,
            scale: RATE as u32,
            entry: aac_entry(audio::KBPS),
            name: name.to_string(),
            size: (0, 0),
            skip,
            length: Some(ticks(end, RATE)),
        });
    }
    all.sort_by_key(|(_, _, p)| p.time());
    let mut waiting: Vec<Option<&Kept>> = vec![None; heads.len()];
    let mut w = Writer::create(path, heads, all.len())?;
    let mut put = |track: usize, scale: i64, p: &Kept, until: i64| -> io::Result<()> {
        // A packet lasts until the next one, so that nothing shifts when some are missing.
        let long = (ticks(until, scale) - ticks(p.time(), scale)).max(1) as u32;
        match (track, head.codec) {
            (0, Codec::Av1) => w.write(0, &av1::to_mp4(p.data())?, long, p.key()),
            (0, Codec::Hevc) => w.write(0, &hevc::to_mp4(p.data())?, long, p.key()),
            (0, Codec::H264) => w.write(0, &h264::to_mp4(p.data())?, long, p.key()),
            _ => w.write(track, p.data(), long, true),
        }
    };
    for (track, scale, p) in all {
        if let Some(before) = waiting[track].replace(p) {
            put(track, scale, before, p.time())?;
        }
    }
    for (track, p) in waiting.into_iter().enumerate() {
        if let Some(p) = p {
            put(track, if track == 0 { TICKS } else { RATE }, p, p.end())?;
        }
    }
    w.finish()?;
    Ok(())
}

fn write_by_windows(path: &Path, tracks: &[(Arc<Type>, Vec<Kept>)], start: i64, end: i64) -> Result<()> {
    // SAFETY: plain Media Foundation calls on objects owned here.
    unsafe {
        let mut attr = None;
        MFCreateAttributes(&mut attr, 1)?;
        if let Some(a) = &attr {
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        }
        let w = MFCreateSinkWriterFromURL(&address(path), None, attr.as_ref())?;
        let mut all: Vec<(u32, &Kept)> = vec![];
        for (ty, packets) in tracks {
            // Same type in and out means the packets go through untouched.
            let s = w.AddStream(&ty.0)?;
            w.SetInputMediaType(s, &ty.0, None)?;
            all.extend(
                packets
                    .iter()
                    .filter(|p| p.time() + p.duration() / 2 >= start && p.time() < end)
                    .map(|p| (s, p)),
            );
        }
        all.sort_by_key(|(_, p)| p.time());
        w.BeginWriting()?;
        let mut brake = true;
        for (s, p) in all {
            if p.key() && brake {
                brake = catch_up(&w);
            }
            let m = sample(p.data(), (p.time() - start).max(0), p.duration())?;
            if p.key() {
                m.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            w.WriteSample(s, &m)?;
        }
        w.Finalize()?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rustysteel_media::{gpu, mf, mp4::Mp4, sound};
    use windows::Win32::System::{
        Com::{CoInitializeEx, COINIT_MULTITHREADED},
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::GetCurrentProcess,
    };

    /// What an encoder says of pictures of 1920x1080, four a second
    pub(crate) fn kind() -> IMFMediaType {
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
    fn continuous_screen_packets_are_written_as_one_sixty_second_mp4() {
        let part = clock::SECOND / 4;
        let mut ring = crate::ring::Ring::new(60 * clock::SECOND, 1024);
        for i in 0..240 {
            // Synthetic encoded packets, not the user's screen: different bytes
            // mark 50 seconds of game and 10 seconds of desktop in one stream.
            ring.push(&mf::Packet {
                data: [0, 0, 0, 1, 0x65, 0x55, 0x55, if i < 200 { 0x55 } else { 0x66 }].into(),
                time: i * part,
                duration: part,
                key: true,
            });
        }
        let path = std::env::temp_dir().join(format!("rustysteel-continuous-{}.mp4", std::process::id()));
        let seconds = write_mp4(&path, &[(Arc::new(Type(kind())), ring.since(0))], &[]).unwrap();
        assert_eq!(seconds, 60.0);
        assert_eq!(Mp4::open(&path).unwrap().picture().unwrap().packets.len(), 240);
        std::fs::remove_file(path).unwrap();
    }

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
            enc.encode(&[[0; 2]; 480], i * clock::SECOND / 100, |p| heard.push(p.into())).unwrap();
        }
        let top = std::env::temp_dir().join(format!("rustysteel-deep-{}", std::process::id()));
        let folder = top.join("a".repeat(120)).join("b".repeat(120));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("Game 2026-12-24 00-01-30.mp4");
        assert!(path.as_os_str().len() > 260);
        write_mp4(
            &path,
            &[
                (Arc::new(Type(picture)), pictures.map(Kept::from).collect()),
                (Arc::new(Type(sounds)), heard),
            ],
            &["Game"],
        )
        .unwrap();
        assert_eq!(Mp4::open(&path).unwrap().picture().unwrap().packets.len(), 8);
        let music = sound::Music::open(&path).unwrap().all(1 << 20).unwrap();
        assert!(music.len() > 80_000, "{}", music.len());
        let (dev, _) = gpu::device().unwrap();
        gpu::Decoder::open(&path, &gpu::manager(&dev).unwrap()).unwrap();
        std::fs::remove_dir_all(top).unwrap();
    }

    /// Sound that starts before the picture, sound that starts late, and sound with a hole, all heard when they happened
    #[test]
    fn nothing_shifts() {
        let picture = kind();
        let ms = clock::SECOND / 1000;
        let (_, sounds) = sound::AacEncoder::new(192).unwrap();
        let sounds = Arc::new(Type(sounds));
        let packet = |time: i64, duration, key| {
            Kept::from(mf::Packet {
                data: [0, 0, 0, 1, if key { 0x65 } else { 0x41 }, 0x55, 0x55].into(),
                time,
                duration,
                key,
            })
        };
        // Eight seconds in, with a picture that comes twice as late as the others
        let at = 8000 * ms;
        let pictures = [0, 250, 500, 1000, 1250].map(|t| packet(at + t * ms, 250 * ms, t % 1000 == 0)).to_vec();
        let track = |times: &[i64]| -> Vec<Kept> { times.iter().map(|t| packet(at + t * ms, 20 * ms, true)).collect() };
        let early: Vec<i64> = (-50..100).map(|i| i * 20 - 7).collect();
        let late: Vec<i64> = (15..75).map(|i| i * 20).collect();
        let hole: Vec<i64> = (0..75).filter(|i| !(20..40).contains(i)).map(|i| i * 20).collect();
        let path = std::env::temp_dir().join(format!("rustysteel-shift-{}.mp4", std::process::id()));
        let tracks = [
            (Arc::new(Type(picture)), pictures),
            (sounds.clone(), track(&early)),
            (sounds.clone(), track(&late)),
            (sounds, track(&hole)),
        ];
        assert_eq!(write_mp4(&path, &tracks, &["Mic", "Game", "Chat"]).unwrap(), 1.5);
        let clip = Mp4::open(&path).unwrap();
        let shown = |t: &mp4::Track| -> Vec<i64> { t.packets.iter().map(|p| (t.shown(p) + ms / 2).div_euclid(ms)).collect() };
        let picture = clip.picture().unwrap();
        assert_eq!(shown(picture), [0, 250, 500, 1000, 1250]);
        assert_eq!(
            picture.packets.iter().map(|p| p.key).collect::<Vec<_>>(),
            [true, false, false, true, false]
        );
        let heard: Vec<_> = clip.sounds().collect();
        assert_eq!(heard.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Mic", "Game", "Chat"]);
        assert_eq!(shown(heard[0]), early.into_iter().filter(|t| (-19..1500).contains(t)).collect::<Vec<_>>());
        assert_eq!(shown(heard[1]), late);
        assert_eq!(shown(heard[2]), hole);
        for t in heard {
            assert!((t.length() - 1500 * ms).abs() < 21 * ms, "{}", t.length());
        }
        drop(clip);
        std::fs::remove_file(path).unwrap();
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
        let one = Kept::from(mf::Packet {
            data: data.into(),
            time: 0,
            duration: part,
            key: true,
        });
        let (mut enc, kind) = sound::AacEncoder::new(192).unwrap();
        let mut heard = vec![];
        for i in 0..COUNT * 25 {
            enc.encode(&[[0; 2]; 480], i * clock::SECOND / 100, |p| heard.push(p.into())).unwrap();
        }
        let path = std::env::temp_dir().join(format!("rustysteel-large-{}.mp4", std::process::id()));
        let began = Instant::now();
        let tracks = [
            (Arc::new(Type(picture)), (0..COUNT).map(|i| one.at(i * part)).collect()),
            (Arc::new(Type(kind)), heard),
        ];
        let written = write_mp4(&path, &tracks, &["Game"]);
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
        assert!(m.PeakPagefileUsage < 200 << 20);
    }
}
