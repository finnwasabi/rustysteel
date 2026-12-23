//! Records one window or screen: scaling and encoding on the GPU. Frames never leave it.
use crate::{
    clock,
    eye::{Eye, Look},
    media,
    ring::{Packet, Ring},
    source::{Source, Target},
};
use rustysteel_common::{config::Capture, log};
use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};
use windows::{
    core::{Interface, Result, BOOL, GUID},
    Win32::{
        Foundation::{E_FAIL, HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::*,
            Dxgi::{Common::*, IDXGIDevice},
        },
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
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
fn fit(from: RECT, (ow, oh): (u32, u32)) -> RECT {
    let (sw, sh) = (from.right - from.left, from.bottom - from.top);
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
        let _ = dev.cast::<IDXGIDevice>()?.SetGPUThreadPriority(-3); // the game goes first

        let mut source = Source::open(&dev, &job.target, cfg)?;
        let (w, h) = source.size();
        let out = output_size(w, h, cfg.height);
        log!("source {w}x{h}, recording {}x{} at {} fps, {}", out.0, out.1, cfg.fps, cfg.codec);

        let enc = encoder(&dev, out, cfg)?;
        let events: IMFMediaEventGenerator = enc.cast()?;
        let scaler = Scaler {
            dev: dev.cast()?,
            ctx: ctx.cast()?,
            fps: cfg.fps,
        };
        let mut path: Option<Path> = None;
        let mut eye = job.look.clone().map(|to| Eye::new(&dev, &ctx, to));
        let surfaces = (0..SURFACES).map(|_| surface(&dev, out)).collect::<Result<Vec<_>>>()?;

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
                        if path.as_ref().is_none_or(|p| p.from != i.part) {
                            path = Some(scaler.path(i.part, fit(i.part, out), out, false)?);
                        }
                        used += 1;
                        if let Some(p) = &path {
                            scaler.run(p, &i.texture, &surfaces[used % SURFACES])?;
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
                    let Some(p) = output(&enc)? else { continue };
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
    let codec = match cfg.codec.as_str() {
        "hevc" => MFVideoFormat_HEVC,
        "av1" => MFVideoFormat_AV1,
        _ => MFVideoFormat_H264,
    };
    let wanted = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: codec,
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
        log!("no hardware encoder for {}", cfg.codec);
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
    let output = ty(&codec)?;
    output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
    if codec == MFVideoFormat_H264 {
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
    }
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

/// Scales and converts with the GPU's video processor.
pub struct Scaler {
    dev: ID3D11VideoDevice,
    ctx: ID3D11VideoContext1,
    fps: u32,
}

/// The way from one part of a picture to a picture of another size
pub struct Path {
    all: ID3D11VideoProcessorEnumerator,
    one: ID3D11VideoProcessor,
    pub from: RECT,
    /// Made once for each texture
    views: RefCell<Views>,
}

type Views = (
    Vec<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
);

impl Scaler {
    /// To `to` inside a picture of the size `out`, as NV12 for the encoder or as RGB.
    ///
    /// # Safety
    /// Only on the thread that owns the device context.
    pub unsafe fn path(&self, from: RECT, to: RECT, out: (u32, u32), rgb: bool) -> Result<Path> {
        let rate = DXGI_RATIONAL {
            Numerator: self.fps,
            Denominator: 1,
        };
        let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: (from.right - from.left) as u32,
            InputHeight: (from.bottom - from.top) as u32,
            OutputFrameRate: rate,
            OutputWidth: out.0,
            OutputHeight: out.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let e = self.dev.CreateVideoProcessorEnumerator(&d)?;
        let p = self.dev.CreateVideoProcessor(&e, 0)?;
        let c = &self.ctx;
        let space = if rgb {
            DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709
        } else {
            DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709
        };
        c.VideoProcessorSetStreamColorSpace1(&p, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        c.VideoProcessorSetOutputColorSpace1(&p, space);
        c.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false); // no driver "enhancements"
        c.VideoProcessorSetStreamSourceRect(&p, 0, true, Some(&from));
        c.VideoProcessorSetStreamDestRect(&p, 0, true, Some(&to));
        Ok(Path {
            all: e,
            one: p,
            from,
            views: RefCell::default(),
        })
    }

    /// # Safety
    /// As for `path`.
    pub unsafe fn run(&self, path: &Path, from: &ID3D11Texture2D, to: &ID3D11Texture2D) -> Result<()> {
        let mut views = path.views.borrow_mut();
        if !views.0.iter().any(|v| v.0 == *from) {
            let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut v = None;
            self.dev.CreateVideoProcessorInputView(from, &path.all, &d, Some(&mut v))?;
            views.0.truncate(3); // the source changes its textures now and then
            views.0.insert(0, (from.clone(), v.ok_or(E_FAIL)?));
        }
        if !views.1.iter().any(|v| v.0 == *to) {
            let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut v = None;
            self.dev.CreateVideoProcessorOutputView(to, &path.all, &d, Some(&mut v))?;
            views.1.push((to.clone(), v.ok_or(E_FAIL)?));
        }
        let iv = views.0.iter().find(|v| v.0 == *from).map(|v| v.1.clone());
        let ov = views.1.iter().find(|v| v.0 == *to).map(|v| v.1.clone()).ok_or(E_FAIL)?;
        let mut s = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: BOOL(1),
            pInputSurface: ManuallyDrop::new(iv),
            ..Default::default()
        };
        let r = self.ctx.VideoProcessorBlt(&path.one, &ov, 0, std::slice::from_ref(&s));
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
        let from = RECT {
            left: 9,
            top: 9,
            right: 1449,
            bottom: 1089,
        };
        let r = fit(from, (1920, 1080));
        assert_eq!((r.left, r.top, r.right, r.bottom), (240, 0, 1680, 1080));
    }
}
