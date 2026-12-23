//! Records one window or screen: scaling and encoding on the GPU. Frames never leave it.
use crate::{
    clock,
    eye::{Eye, Look},
    media,
    ring::Ring,
    source::{Source, Target},
};
use rustysteel_common::{config::Capture, log};
use rustysteel_media::gpu::{self, Codec, Encoding, Path, Rate, Scaler};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::{Interface, Result},
    Win32::{Foundation::RECT, Graphics::Direct3D11::ID3D11Texture2D, Media::MediaFoundation::*},
};

/// Textures given to the encoder in turn. It holds a few at a time.
const SURFACES: usize = 8;

/// Output size for a source: the wanted height, the source's shape, even numbers, never larger than the source.
pub fn output_size(w: i32, h: i32, height: u32) -> (u32, u32) {
    let (w, h) = (w.max(2) as u32, h.max(2) as u32);
    let oh = height.min(h) & !1;
    let ow = ((w as u64 * oh as u64 + h as u64) / (2 * h as u64)) as u32 * 2; // nearest even
    (ow.max(2), oh.max(2))
}

/// What a recording needs besides the picture
pub struct Job {
    pub target: Target,
    pub cfg: Capture,
    pub ring: Arc<Mutex<Ring>>,
    pub stop: Arc<AtomicBool>,
    /// Gets the encoder's output type once it is known.
    pub ready: mpsc::Sender<media::Type>,
    /// Gets the part of the picture that shows what happened, a few times a second.
    pub look: Option<mpsc::SyncSender<Look>>,
}

#[allow(non_upper_case_globals)] // Windows names in the match below
/// Records until `stop` is set or the window closes.
pub fn record(job: &Job) -> Result<()> {
    let (cfg, stop) = (&job.cfg, &job.stop);
    // SAFETY: every object is created and used on this thread, except the frame pool, which is free threaded.
    unsafe {
        let (dev, ctx) = gpu::device()?;
        let mut source = Source::open(&dev, &job.target, cfg)?;
        let (w, h) = source.size();
        let out = output_size(w, h, cfg.height);
        log!("source {w}x{h}, recording {}x{} at {} fps, {}", out.0, out.1, cfg.fps, cfg.codec);

        let encoding = Encoding {
            codec: match cfg.codec.as_str() {
                "hevc" => Codec::Hevc,
                "av1" => Codec::Av1,
                _ => Codec::H264,
            },
            size: out,
            fps: (cfg.fps, 1),
            kbps: cfg.bitrate_kbps,
            key_every: cfg.fps, // a key frame every second, so clips start close to where they should
            rate: Rate::Constant,
            high: true,
        };
        let enc = gpu::encoder(&gpu::manager(&dev)?, &encoding, |e| log!("{e}"))?;
        let events: IMFMediaEventGenerator = enc.cast()?;
        let scaler = Scaler::new(&dev, &ctx)?;
        let mut path: Option<(Path, RECT)> = None;
        let mut eye = job.look.clone().map(|to| Eye::new(&dev, &ctx, to));
        let surfaces = (0..SURFACES).map(|_| gpu::surface(&dev, out)).collect::<Result<Vec<_>>>()?;

        enc.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        enc.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let origin = clock::now();
        let due = |tick: i64| origin + tick * clock::SECOND / cfg.fps as i64;
        let (mut tick, mut used, mut late, mut still, mut sent) = (0i64, 0usize, 0i64, 0i64, false);
        while !stop.load(Relaxed) && !job.target.gone() {
            let event = events.GetEvent(MF_EVENT_FLAG_NONE)?;
            event.GetStatus()?.ok()?;
            match MF_EVENT_TYPE(event.GetType()? as i32) {
                METransformNeedInput => {
                    let ahead = due(tick) - clock::now();
                    if ahead > 0 {
                        std::thread::sleep(Duration::from_nanos(ahead as u64 * 100));
                    } else {
                        // Behind by more than a frame: leave the missed ones out rather than bunch them up.
                        let missed = -ahead * cfg.fps as i64 / clock::SECOND;
                        tick += missed;
                        late += missed;
                    }
                    let mut image = source.next()?;
                    while image.is_none() && used == 0 && !stop.load(Relaxed) && !job.target.gone() {
                        std::thread::sleep(Duration::from_millis(5)); // a still window sends its first frame late
                        image = source.next()?;
                        tick = tick.max((clock::now() - origin) * cfg.fps as i64 / clock::SECOND);
                    }
                    if let Some(i) = &image {
                        if path.as_ref().is_none_or(|p| p.1 != i.part) {
                            let size = ((i.part.right - i.part.left) as u32, (i.part.bottom - i.part.top) as u32);
                            path = Some((i.way(&scaler, &i.part, &gpu::fit(size, out), (out, gpu::VIDEO), cfg.fps)?, i.part));
                        }
                        used += 1;
                        if let Some((p, _)) = &path {
                            scaler.run(p, (&i.texture, 0), (&surfaces[used % SURFACES], 0))?;
                        }
                        if let Some(e) = &mut eye {
                            e.look(&scaler, i)?;
                        }
                        source.done();
                    } else if used == 0 {
                        break;
                    } else {
                        still += 1; // nothing new, so the last picture goes in once more
                    }
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &surfaces[used % SURFACES], 0, false)?;
                    b.SetCurrentLength(b.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                    let s = MFCreateSample()?;
                    s.AddBuffer(&b)?;
                    s.SetSampleTime(due(tick))?;
                    s.SetSampleDuration(clock::SECOND / cfg.fps as i64)?;
                    enc.ProcessInput(0, &s, 0)?;
                    tick += 1;
                }
                METransformHaveOutput => {
                    let Some(p) = gpu::output(&enc)? else { continue };
                    if !sent {
                        sent = true;
                        let _ = job.ready.send(media::Type(enc.GetOutputCurrentType(0)?));
                    }
                    job.ring.lock().unwrap_or_else(|e| e.into_inner()).push(p);
                }
                _ => {}
            }
        }
        log!("recorded {tick} frames, left out {late}, repeated {still}");
        // This process ends after each recording. Releasing these can hang in the driver when the window is gone,
        // so they are left for Windows to clean up. Only the capture is ended by hand, for the sake of Windows' own service.
        source.close();
        std::mem::forget((source, enc, events, scaler, path, eye, surfaces, dev, ctx));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_keeps_the_shape_and_never_enlarges() {
        assert_eq!(output_size(2560, 1440, 1080), (1920, 1080));
        assert_eq!(output_size(3440, 1440, 1080), (2580, 1080));
        assert_eq!(output_size(1280, 720, 1080), (1280, 720));
        assert_eq!(output_size(1281, 721, 1080), (1280, 720));
        assert_eq!(output_size(1440, 1080, 1080), (1440, 1080));
    }
}
