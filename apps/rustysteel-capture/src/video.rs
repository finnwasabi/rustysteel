//! Records one window: Windows Graphics Capture, scaling on the GPU, hardware H.264. Frames never leave the GPU.
use crate::{
    clock, media,
    ring::{Packet, Ring},
};
use rustysteel_common::{config::Capture, log};
use std::{
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::{factory, Interface, Result, BOOL, GUID},
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{E_FAIL, HMODULE, HWND, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
        Media::MediaFoundation::*,
        System::{
            Com::CoTaskMemFree,
            Variant::VARIANT,
            WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
        },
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

/// Where a source of another shape goes after the window changed size: centred, with black bars.
fn fit(sw: i32, sh: i32, (ow, oh): (u32, u32)) -> RECT {
    let scale = f64::min(ow as f64 / sw as f64, oh as f64 / sh as f64);
    let (w, h) = ((sw as f64 * scale).round() as i32, (sh as f64 * scale).round() as i32);
    let (x, y) = ((ow as i32 - w) / 2, (oh as i32 - h) / 2);
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

#[allow(non_upper_case_globals)] // Windows names in the match below
/// Records until `stop` is set or the window closes. Sends the encoder's output type once it is known.
pub fn record(window: HWND, cfg: &Capture, ring: &Mutex<Ring>, stop: &AtomicBool, ready: &mpsc::Sender<media::Type>) -> Result<()> {
    // SAFETY: every object is created and used on this thread, except the frame pool, which is free threaded.
    unsafe {
        let (mut dev, mut ctx) = (None, None);
        let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (dev, ctx) = (dev.ok_or(E_FAIL)?, ctx.ok_or(E_FAIL)?);
        let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let dxgi: IDXGIDevice = dev.cast()?;
        let _ = dxgi.SetGPUThreadPriority(-3); // the game goes first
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

        let enc = encoder(&dev, out, cfg)?;
        let events: IMFMediaEventGenerator = enc.cast()?;
        let scaler = Scaler {
            dev: dev.cast()?,
            ctx: ctx.cast()?,
            out,
            fps: cfg.fps,
        };
        let mut path = scaler.path(size)?;
        let surfaces = (0..SURFACES).map(|_| surface(&dev, out)).collect::<Result<Vec<_>>>()?;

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
                        path = scaler.path(size)?;
                    }
                    let image: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
                    let target = &surfaces[used % SURFACES];
                    used += 1;
                    scaler.run(&path, &image, target)?;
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
                    let Some(p) = output(&enc)? else { continue };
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

/// # Safety
/// `enc` must have just reported that it has output.
unsafe fn output(enc: &IMFTransform) -> Result<Option<Packet>> {
    let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
    let mut status = 0;
    let r = enc.ProcessOutput(0, &mut o, &mut status);
    let s = ManuallyDrop::take(&mut o[0].pSample);
    ManuallyDrop::drop(&mut o[0].pEvents);
    match r {
        Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
            enc.SetOutputType(0, &enc.GetOutputAvailableType(0, 0)?, 0)?;
            return Ok(None);
        }
        r => r?,
    }
    let s = s.ok_or(E_FAIL)?;
    Ok(Some(Packet {
        data: media::bytes(&s.ConvertToContiguousBuffer()?)?,
        time: s.GetSampleTime()?,
        duration: s.GetSampleDuration()?,
        key: s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1,
    }))
}

unsafe fn encoder(dev: &ID3D11Device, (w, h): (u32, u32), cfg: &Capture) -> Result<IMFTransform> {
    let wanted = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let (mut list, mut n) = (std::ptr::null_mut(), 0);
    MFTEnumEx(
        MFT_CATEGORY_VIDEO_ENCODER,
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        None,
        Some(&wanted),
        &mut list,
        &mut n,
    )?;
    let mut found: Vec<IMFActivate> = std::slice::from_raw_parts_mut(list, if list.is_null() { 0 } else { n as usize })
        .iter_mut()
        .filter_map(Option::take)
        .collect();
    CoTaskMemFree(Some(list.cast()));
    if found.is_empty() {
        log!("no hardware H.264 encoder");
        return Err(MF_E_NOT_FOUND.into());
    }
    let enc: IMFTransform = found.remove(0).ActivateObject()?;
    let attr = enc.GetAttributes()?;
    attr.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
    let _ = attr.SetUINT32(&MF_LOW_LATENCY, 1);
    let (mut token, mut manager) = (0, None);
    MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
    let manager = manager.ok_or(E_FAIL)?;
    manager.ResetDevice(dev, token)?;
    enc.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
    let bitrate = cfg.bitrate_kbps * 1000;
    let api: ICodecAPI = enc.cast()?;
    for (key, v) in [
        (CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_CBR.0 as u32),
        (CODECAPI_AVEncCommonMeanBitRate, bitrate),
        (CODECAPI_AVEncMPVGOPSize, cfg.fps), // a key frame every second, so clips start close to where they should
    ] {
        if let Err(e) = api.SetValue(&key, &VARIANT::from(v)) {
            log!("encoder option {key:?} refused: {e}");
        }
    }
    let ty = |sub: &GUID| -> Result<IMFMediaType> {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, (w as u64) << 32 | h as u64)?;
        t.SetUINT64(&MF_MT_FRAME_RATE, (cfg.fps as u64) << 32 | 1)?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    };
    let output = ty(&MFVideoFormat_H264)?;
    output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
    output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
    enc.SetOutputType(0, &output, 0)?;
    enc.SetInputType(0, &ty(&MFVideoFormat_NV12)?, 0)?;
    Ok(enc)
}

unsafe fn surface(dev: &ID3D11Device, (w, h): (u32, u32)) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32,
        ..Default::default()
    };
    let mut t = None;
    dev.CreateTexture2D(&d, None, Some(&mut t))?;
    t.ok_or_else(|| E_FAIL.into())
}

/// Scales and converts to NV12 with the GPU's video processor.
struct Scaler {
    dev: ID3D11VideoDevice,
    ctx: ID3D11VideoContext1,
    out: (u32, u32),
    fps: u32,
}

type Path = (ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor);

impl Scaler {
    unsafe fn path(&self, src: SizeInt32) -> Result<Path> {
        let rate = DXGI_RATIONAL {
            Numerator: self.fps,
            Denominator: 1,
        };
        let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: src.Width as u32,
            InputHeight: src.Height as u32,
            OutputFrameRate: rate,
            OutputWidth: self.out.0,
            OutputHeight: self.out.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let e = self.dev.CreateVideoProcessorEnumerator(&d)?;
        let p = self.dev.CreateVideoProcessor(&e, 0)?;
        let c = &self.ctx;
        c.VideoProcessorSetStreamColorSpace1(&p, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        c.VideoProcessorSetOutputColorSpace1(&p, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
        c.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false); // no driver "enhancements"
        c.VideoProcessorSetStreamDestRect(&p, 0, true, Some(&fit(src.Width, src.Height, self.out)));
        Ok((e, p))
    }

    unsafe fn run(&self, path: &Path, from: &ID3D11Texture2D, to: &ID3D11Texture2D) -> Result<()> {
        let (mut iv, mut ov) = (None, None);
        let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        self.dev.CreateVideoProcessorInputView(from, &path.0, &id, Some(&mut iv))?;
        self.dev.CreateVideoProcessorOutputView(to, &path.0, &od, Some(&mut ov))?;
        let ov = ov.ok_or(E_FAIL)?;
        let mut s = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(iv),
            ..Default::default()
        };
        let r = self.ctx.VideoProcessorBlt(&path.1, &ov, 0, std::slice::from_ref(&s));
        ManuallyDrop::drop(&mut s.pInputSurface);
        r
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

    #[test]
    fn another_shape_is_centred() {
        let r = fit(1440, 1080, (1920, 1080));
        assert_eq!((r.left, r.top, r.right, r.bottom), (240, 0, 1680, 1080));
    }
}
