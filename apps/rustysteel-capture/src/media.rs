//! Media Foundation helpers and the MP4 writer. Packets are copied into the file, never encoded again.
use crate::{clock, ring::Packet};
use rustysteel_media::mf::sample;
use std::{path::Path, sync::Arc};
use windows::{
    core::{Result, HSTRING},
    Win32::Media::MediaFoundation::*,
};

pub struct Type(pub IMFMediaType);
// SAFETY: media types are free threaded, and nobody changes them once they are built.
unsafe impl Send for Type {}
// SAFETY: as above.
unsafe impl Sync for Type {}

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
        let w = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, attr.as_ref())?;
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
        for (s, p) in all {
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
