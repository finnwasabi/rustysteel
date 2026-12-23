//! Records one window: Windows Graphics Capture, scaling on the GPU, hardware H.264. Frames never leave the GPU.
use crate::{clock, media, ring::Ring};
use rustysteel_common::{config::Capture, log};
use rustysteel_media::gpu::{self, Encoding, Path, Rate, Scaler};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::{factory, Interface, Result},
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::HWND,
        Graphics::{Direct3D11::ID3D11Texture2D, Dxgi::IDXGIDevice},
        Media::MediaFoundation::*,
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
        UI::WindowsAndMessaging::IsWindow,
    },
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

#[allow(non_upper_case_globals)] // Windows names in the match below
/// Records until `stop` is set or the window closes. Sends the encoder's output type once it is known.
pub fn record(window: HWND, cfg: &Capture, ring: &Mutex<Ring>, stop: &AtomicBool, ready: &mpsc::Sender<media::Type>) -> Result<()> {
    // SAFETY: every object is created and used on this thread, except the frame pool, which is free threaded.
    unsafe {
        let (dev, ctx) = gpu::device()?;
        let dxgi: IDXGIDevice = dev.cast()?;
        let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()?;

        let item: GraphicsCaptureItem = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForWindow(window)?;
        let mut size = item.Size()?;
        let out = output_size(size.Width, size.Height, cfg.height);
        log!("window {}x{}, recording {}x{} at {} fps", size.Width, size.Height, out.0, out.1, cfg.fps);
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsBorderRequired(false);
        let closed = Arc::new(AtomicBool::new(false));
        let on_close = closed.clone();
        item.Closed(&TypedEventHandler::new(move |_, _| {
            on_close.store(true, Relaxed);
            Ok(())
        }))?;

        let encoding = Encoding {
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
        let path_from = |size: SizeInt32| -> Result<Path> {
            let from = (size.Width as u32, size.Height as u32);
            let path = scaler.path((from, gpu::RGB), (out, gpu::VIDEO), cfg.fps, false)?;
            scaler.place(&path, None, &gpu::fit(from, out));
            Ok(path)
        };
        let mut path = path_from(size)?;
        let surfaces = (0..SURFACES).map(|_| gpu::surface(&dev, out)).collect::<Result<Vec<_>>>()?;

        session.StartCapture()?;
        enc.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        enc.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let origin = clock::now();
        let due = |tick: i64| origin + tick * clock::SECOND / cfg.fps as i64;
        let (mut tick, mut used, mut late, mut sent) = (0i64, 0usize, 0i64, false);
        let mut frame: Option<Direct3D11CaptureFrame> = None;
        let ended = || stop.load(Relaxed) || closed.load(Relaxed) || !IsWindow(Some(window)).as_bool(); // Closed can come late or never
        while !ended() {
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
                    loop {
                        while let Ok(f) = pool.TryGetNextFrame() {
                            if let Some(old) = frame.replace(f) {
                                let _ = old.Close();
                            }
                        }
                        if frame.is_some() || ended() {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(2)); // a still window sends its first frame late
                        tick = tick.max((clock::now() - origin) * cfg.fps as i64 / clock::SECOND);
                    }
                    let Some(f) = &frame else { break };
                    let now = f.ContentSize()?;
                    if now != size && now.Width > 0 && now.Height > 0 {
                        size = now;
                        pool.Recreate(&rt, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
                        path = path_from(size)?;
                    }
                    let image: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
                    let target = &surfaces[used % SURFACES];
                    used += 1;
                    scaler.run(&path, (&image, 0), (target, 0))?;
                    let b = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, target, 0, false)?;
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
                        let _ = ready.send(media::Type(enc.GetOutputCurrentType(0)?));
                    }
                    ring.lock().unwrap_or_else(|e| e.into_inner()).push(p);
                }
                _ => {}
            }
        }
        log!("recorded {tick} frames, left out {late}");
        // This process ends after each recording. Releasing these can hang in the driver when the window is gone,
        // so they are left for Windows to clean up.
        std::mem::forget((session, pool, frame, item, enc, events, scaler, path, surfaces, dxgi, rt, dev, ctx));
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
